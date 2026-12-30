//! O motor da listagem: o CrudRuntime do ptah PHP (o BaseCrud sem Livewire),
//! com o estado da listagem, as preferencias da tela por usuario, o schema, a
//! pagina de linhas (celulas, estilo, acoes, link), os totais, as quebras e as
//! acoes em massa.
//!
//! Regras de estado (as do PHP):
//!  - o que a tela E (tabela, config) vem do registro da tela, nunca do pedido;
//!  - o que a pessoa PEDIU vem do pedido e passa pela mesma validacao de cada
//!    propriedade (`updatedSort()`...);
//!  - `restore` reabre onde a pessoa parou (busca, filtros, pagina salvos);
//!    `remember` grava o que este pedido aplicou. Ordem, itens por pagina,
//!    colunas e filtros salvos sao sempre os da preferencia.

use laravel::db::{self, Condition, Values, col};
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::catalog::{Catalog, is_plain, is_safe};
use crate::config::{self, Col, ScreenConfig, scalar_text};
use crate::filters::{self, Ctx, Filter, Kind, Target};
use crate::gate::{self, Action};
use crate::lang::{self, t, tr};
use crate::listing_charts::{self, ListingChart};
use crate::listing_tabs::{self, ListingTab, TabFilter};
use crate::row::JsonRow;
use crate::screens::{self, Screen};
use crate::aggregate::{self, Aggregate};
use crate::{bulk, php, prefs, relations, render};

/// Os valores de um filtro de varios valores (BaseCrud::FILTER_LIST_MAX).
pub const FILTER_LIST_MAX: usize = 100;
/// "(vazio)" / "(preenchido)" de um select (1.46.0).
pub const FILTER_EMPTY: &str = "__ptah_empty__";
pub const FILTER_FILLED: &str = "__ptah_filled__";
/// O teto de "selecionar todos os N resultados" (1.61.0).
pub const SELECT_ALL_MATCHING_CAP: u64 = 1000;
const ADVANCED_OPERATORS: [&str; 10] = ["=", "!=", ">", ">=", "<", "<=", "LIKE", "NOT LIKE", "LIKE_START", "LIKE_END"];
const ADVANCED_MAX_ROWS: usize = 20;
const MAX_PER_PAGE: i64 = 200;

/// O que esta pessoa pode nesta tela.
#[derive(Debug, Clone, Copy, Default)]
pub struct Perms {
    pub read: bool,
    pub create: bool,
    pub update: bool,
    pub delete: bool,
    pub restore: bool,
    /// O gate `permissions.export` (o `canExport` do PHP). O recurso ligado (`exportConfig.enabled`)
    /// e o `export_on()`: o PHP separa os dois (paridade 1.67.6).
    pub export: bool,
}

/// Um JOIN de `joins` ja conferido contra o banco.
#[derive(Debug, Clone)]
struct Join {
    inner: bool,
    table: String,
    first: String,
    second: String,
    select: Vec<(String, String)>,
}

/// O estado da listagem que o `ptah:why-empty` liga camada por camada.
#[derive(Debug, Clone, Default)]
pub(crate) struct Layers {
    pub trashed: bool,
    pub scope: Option<(String, i64)>,
    pub search: String,
    pub filters: Map<String, Value>,
    pub operators: Map<String, Value>,
    pub url_filters: Map<String, Value>,
    pub advanced: Vec<Value>,
    pub date_ranges: Map<String, Value>,
    pub date_operators: Map<String, Value>,
    pub quick_date: String,
}

/// Quantos registros se comparam.
pub(crate) const COMPARE_MIN: usize = 2;
pub(crate) const COMPARE_MAX: usize = 10;

pub struct Runtime {
    pub screen: Screen,
    /// A empresa ativa (`companyFilter` do PHP), com o modulo de empresas.
    pub company: Option<i64>,
    /// O escopo da tela: (coluna `companyField`, empresa), quando a tabela tem a coluna.
    pub scope: Option<(String, i64)>,
    /// A chave das preferencias (`crud.{tabela}`, por empresa com o modulo): a do model no PHP.
    prefs_key: String,
    pub cfg: ScreenConfig,
    pub user: Option<Value>,
    pub catalog: Catalog,
    pub perms: Perms,
    /// As habilidades nomeadas da config (`actionPermission`, `permission`, `permissions.*`).
    abilities: Vec<(String, bool)>,
    /// `colsRelacaoLink` -> a pagina que ele abre, so das telas que a pessoa pode ler.
    relation_pages: Vec<(String, String)>,
    joins: Vec<Join>,
    joined: Vec<String>,
    distinct: bool,

    // ── O estado da listagem ──
    pub page: u64,
    per_page: i64,
    pub sort: String,
    pub direction: String,
    pub search: String,
    pub filters: Map<String, Value>,
    pub operators: Map<String, Value>,
    pub date_ranges: Map<String, Value>,
    pub date_operators: Map<String, Value>,
    pub quick_date: String,
    quick_date_column: String,
    pub trashed: bool,
    advanced_active: bool,
    advanced: Vec<Value>,
    pub url_filters: Map<String, Value>,
    /// A chave da aba ativa; vazia: todas as linhas.
    tab: String,
    tabs: Vec<ListingTab>,
    charts: Vec<ListingChart>,
    /// As barras ligadas, pela chave do grafico: `=valor`, ou `null`.
    chart_filters: Map<String, Value>,
    without_chart: Option<String>,

    // ── As preferencias ──
    columns: Map<String, Value>,
    column_order: Vec<String>,
    column_widths: Map<String, Value>,
    view_mode: String,
    view_density: String,
    actions_collapsed: bool,
    charts_hidden: bool,
    saved_filters: Map<String, Value>,
    search_history: Vec<String>,
    pub sd_filter_labels: Map<String, Value>,

    remember: bool,
    pub messages: Vec<Value>,
    /// Quantas linhas a listagem tem, depois que os totais as leram.
    counted: Option<u64>,
}

impl Runtime {
    /// O motor desta tela para este pedido: 404 sem a tela, 403 sem permissao de ler.
    /// `restore`: mantem o que a pessoa deixou salvo (busca, filtros, pagina).
    pub async fn new(key: &str, request: &Request, restore: bool) -> laravel::Result<Self> {
        let Some(screen) = screens::resolve(key, request).await? else { laravel::abort!(404) };
        let Some(cfg) = crate::permission::screen_config(&screen, request).await? else { laravel::abort!(404) };
        gate::authorize(&screen, request, Action::Read).await?;
        let user = crate::shell::user_id(request).await?;
        let company = crate::company::current(request).await?;

        let mut abilities: Vec<(String, bool)> = Vec::new();
        let mut names: Vec<String> = cfg.actions.iter().filter_map(|a| a.get("actionPermission").map(scalar_text)).collect();
        for ba in cfg.key("bulkActions").and_then(Value::as_array).into_iter().flatten() {
            names.extend(ba.get("permission").map(scalar_text));
        }
        for intent in ["create", "update", "delete", "restore", "export", "import", "history", "attachments"] {
            names.extend(cfg.permission_gate(intent));
        }
        for name in names.into_iter().map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()) {
            if !abilities.iter().any(|(n, _)| *n == name) {
                let ok = gate::can_ability(&screen, request, &name).await?;
                abilities.push((name, ok));
            }
        }
        let allowed = |name: Option<String>| name.is_none_or(|n| abilities.iter().any(|(a, ok)| *a == n && *ok));
        let perms = Perms {
            read: true,
            create: cfg.allows("create") && allowed(cfg.permission_gate("create")) && gate::can(&screen, request, Action::Create).await?,
            update: cfg.allows("update") && allowed(cfg.permission_gate("update")) && gate::can(&screen, request, Action::Update).await?,
            delete: cfg.allows("delete") && allowed(cfg.permission_gate("delete")) && gate::can(&screen, request, Action::Delete).await?,
            // Restaurar e `update` para a permissao, `showTrashButton` para a config.
            restore: cfg.allows("restore") && allowed(cfg.permission_gate("restore")) && gate::can(&screen, request, Action::Update).await?,
            // Exportar le as mesmas linhas da listagem: o gate de ler (ja conferido) basta.
            export: cfg.allows("export") && allowed(cfg.permission_gate("export")),
        };

        let mut pages: Vec<(String, String)> = Vec::new();
        for c in &cfg.cols {
            let target = c.text("colsRelacaoLink");
            let Some(page) = render::local_page(&target).filter(|_| !pages.iter().any(|(t, _)| *t == target)) else { continue };
            let readable = match screens::by_page(&page) {
                Some(other) => gate::can(&other, request, Action::Read).await?,
                // Nao e uma tela do ptah: a propria pagina decide.
                None => true,
            };
            if readable {
                pages.push((target, page));
            }
        }
        let mut runtime = Self::assemble(screen, cfg, user, company, abilities, perms, restore).await?;
        runtime.relation_pages = pages;
        Ok(runtime)
    }

    /// A celula como a listagem a desenha: com `colsRelacaoLink`, o texto abre o registro
    /// relacionado na tela dele (o `listingCell` do PHP 1.73.0). A exportacao fica com o texto.
    fn listing_cell(&self, c: &Col, raw: &Value, display: &Value, row: &Map<String, Value>) -> String {
        let html = render::cell(c, display, row);
        let target = c.text("colsRelacaoLink");
        match self.relation_pages.iter().find(|(t, _)| *t == target) {
            Some((_, page)) if !crate::links::is(c) => render::relation_link(html, page, raw),
            _ => html,
        }
    }

    /// Pode exportar agora: a permissao (`perms.export`) e o recurso ligado (`exportConfig.enabled`).
    pub(crate) fn export_on(&self) -> bool {
        self.perms.export && self.cfg.key("exportConfig").and_then(|e| e.get("enabled")).is_some_and(render::php_truthy)
    }

    /// O motor de uma tela fora de uma requisicao (o worker da exportacao em fila): sem os gates
    /// do app (eles precisam do pedido; foram conferidos ao pedir e sao relidos no download), so o
    /// que a config permite. None: a tela ou a config nao existem mais.
    pub(crate) async fn for_owner(key: &str, user: Option<Value>, company: Option<i64>) -> laravel::Result<Option<Self>> {
        let screen = match screens::find(key) {
            Some(screen) => screen,
            None => match Box::pin(crate::details::resolve_owner(key, user.clone(), company)).await? {
                Some(screen) => screen,
                None => return Ok(None),
            },
        };
        let owner = crate::permission::service::int_id(user.as_ref());
        let Some(cfg) = crate::permission::owner_config(&screen, owner, company).await? else { return Ok(None) };
        let perms = Perms { read: true, export: true, ..Perms::default() };
        Self::assemble(screen, cfg, user, company, Vec::new(), perms, false).await.map(Some)
    }

    /// O motor de uma tela para o `ptah:why-empty` / `ptah:check` (F5-A): como a tela abre para
    /// este usuario, com as preferencias salvas (restaurar) e a empresa dada. Sem os gates do app.
    pub(crate) async fn for_inspection(key: &str, user: Option<Value>, company: Option<i64>) -> laravel::Result<Option<Self>> {
        let Some(screen) = screens::find(key) else { return Ok(None) };
        let owner = crate::permission::service::int_id(user.as_ref());
        let Some(cfg) = crate::permission::owner_config(&screen, owner, company).await? else { return Ok(None) };
        let perms = Perms { read: true, restore: cfg.allows("restore"), ..Perms::default() };
        Self::assemble(screen, cfg, user, company, Vec::new(), perms, true).await.map(Some)
    }

    /// Tira as camadas da listagem (o `clear()` do WhyEmptyInspector do PHP) e devolve o que havia.
    pub(crate) fn take_layers(&mut self) -> Layers {
        let layers = Layers {
            trashed: self.trashed,
            scope: self.scope.take(),
            search: std::mem::take(&mut self.search),
            filters: std::mem::take(&mut self.filters),
            operators: std::mem::take(&mut self.operators),
            url_filters: std::mem::take(&mut self.url_filters),
            advanced: if self.advanced_active { std::mem::take(&mut self.advanced) } else { Vec::new() },
            date_ranges: std::mem::take(&mut self.date_ranges),
            date_operators: std::mem::take(&mut self.date_operators),
            quick_date: std::mem::take(&mut self.quick_date),
        };
        self.trashed = false;
        self.advanced_active = false;
        layers
    }

    /// Liga de volta uma camada (`trash`, `company`, `search`, `filters`, `dates`, `quick`).
    pub(crate) fn restore_layer(&mut self, layers: &Layers, which: &str) {
        match which {
            "trash" => self.trashed = layers.trashed,
            "company" => self.scope.clone_from(&layers.scope),
            "search" => self.search.clone_from(&layers.search),
            "filters" => {
                self.filters.clone_from(&layers.filters);
                self.operators.clone_from(&layers.operators);
                self.url_filters.clone_from(&layers.url_filters);
                self.advanced.clone_from(&layers.advanced);
                self.advanced_active = !layers.advanced.is_empty();
            }
            "dates" => {
                self.date_ranges.clone_from(&layers.date_ranges);
                self.date_operators.clone_from(&layers.date_operators);
            }
            "quick" => self.quick_date.clone_from(&layers.quick_date),
            _ => {}
        }
    }

    async fn assemble(screen: Screen, cfg: ScreenConfig, user: Option<Value>, company: Option<i64>, abilities: Vec<(String, bool)>, perms: Perms, restore: bool) -> laravel::Result<Self> {
        let catalog = Catalog::with(&cfg.table, cfg.columns.clone());
        let prefs_key = crate::company::screen_preferences_key(&screen, company);
        let saved = prefs::load(user.as_ref(), &prefs_key).await?;
        let scope = company.and_then(|c| crate::company::field(&cfg).map(|f| (f, c)));
        let mut runtime = Self {
            screen,
            company,
            scope,
            prefs_key,
            catalog,
            user,
            perms,
            abilities,
            relation_pages: Vec::new(),
            joins: Vec::new(),
            joined: Vec::new(),
            distinct: false,
            page: 1,
            per_page: 25,
            sort: "id".into(),
            direction: "DESC".into(),
            search: String::new(),
            filters: Map::new(),
            operators: Map::new(),
            date_ranges: Map::new(),
            date_operators: Map::new(),
            quick_date: String::new(),
            quick_date_column: String::new(),
            trashed: false,
            advanced_active: false,
            advanced: Vec::new(),
            url_filters: Map::new(),
            tab: String::new(),
            tabs: Vec::new(),
            charts: Vec::new(),
            chart_filters: Map::new(),
            without_chart: None,
            columns: Map::new(),
            column_order: Vec::new(),
            column_widths: Map::new(),
            view_mode: "auto".into(),
            view_density: "global".into(),
            actions_collapsed: false,
            charts_hidden: false,
            saved_filters: Map::new(),
            search_history: Vec::new(),
            sd_filter_labels: Map::new(),
            remember: false,
            messages: Vec::new(),
            counted: None,
            cfg,
        };
        runtime.load_preferences(&saved);
        runtime.init_columns();
        runtime.validate_joins().await?;
        runtime.read_tabs().await?;
        runtime.read_charts().await?;
        if !restore {
            runtime.forget_listing_state();
        }
        Ok(runtime)
    }

    pub fn remember(&mut self, remember: bool) -> &mut Self {
        self.remember = remember;
        self
    }

    pub(crate) fn ability(&self, name: &str) -> bool {
        let name = name.trim();
        name.is_empty() || self.abilities.iter().any(|(n, ok)| n == name && *ok)
    }

    // ── Preferencias (HasCrudPreferences) ───────────────────────────────────

    fn default_sort(&self) -> (String, String) {
        let column = self.cfg.sort.clone();
        let column = if column != "id" && !self.sort_allowed(&column) { "id".into() } else { column };
        (column, self.cfg.direction.clone())
    }

    fn load_preferences(&mut self, saved: &Value) {
        let (sort, direction) = self.default_sort();
        let Some(blob) = saved.as_object().filter(|o| !o.is_empty()) else {
            // applyDefaultUiPreferences.
            let ui = self.cfg.key("uiPreferences").cloned().unwrap_or(Value::Null);
            self.view_density = if ui.get("compactMode").is_some_and(render::php_truthy) { "compact".into() } else { "global".into() };
            self.per_page = i64::try_from(self.cfg.per_page).unwrap_or(25);
            self.sort = sort;
            self.direction = direction;
            self.quick_date_column = self.configured_quick_column();
            return;
        };
        let table = blob.get("table").cloned().unwrap_or(Value::Null);
        let text = |v: Option<&Value>| v.map(scalar_text).filter(|s| !s.is_empty());
        self.sort = text(table.get("orderBy")).filter(|s| *s == "id" || self.sort_allowed(s)).unwrap_or(sort);
        self.direction = match text(table.get("direction")) {
            Some(d) if d.eq_ignore_ascii_case("ASC") => "ASC".into(),
            Some(_) => "DESC".into(),
            None => direction,
        };
        self.per_page = table.get("perPage").map_or(25, |v| php::float_of(v) as i64);
        self.page = table.get("currentPage").map_or(1, |v| php::float_of(v).max(1.0) as u64);
        self.actions_collapsed = blob.get("ui").and_then(|u| u.get("actionsCollapsed")).is_some_and(render::php_truthy);
        self.charts_hidden = blob.get("ui").and_then(|u| u.get("chartsHidden")).is_some_and(render::php_truthy);
        self.column_order = strings(blob.get("columnOrder"));
        self.column_widths = object(blob.get("columnWidths"));
        self.columns = object(blob.get("columns"));
        let version = blob.get("_version").map(scalar_text).unwrap_or_else(|| "0".into());
        let view_mode = text(blob.get("viewMode")).unwrap_or_else(|| "table".into());
        self.view_mode = if prefs::older_than(&version, "2.2.0") && view_mode == "table" { "auto".into() } else { view_mode };
        let density = text(blob.get("viewDensity")).unwrap_or_else(|| "global".into());
        self.view_density = if density == "comfortable" && prefs::older_than(&version, "2.3.0") { "global".into() } else { density };
        let f = blob.get("filters").cloned().unwrap_or(Value::Null);
        self.filters = object(f.get("lastUsed"));
        self.operators = object(f.get("operators"));
        self.date_ranges = object(f.get("dateRanges"));
        self.date_operators = object(f.get("dateRangeOperators"));
        self.saved_filters = object(f.get("saved"));
        self.quick_date = text(f.get("quickDate")).unwrap_or_default();
        self.quick_date_column = text(f.get("quickDateColumn")).unwrap_or_else(|| self.configured_quick_column());
        self.search = text(f.get("search")).unwrap_or_default();
        self.sd_filter_labels = object(f.get("sdFilterLabels"));
        let adv = blob.get("advancedSearch").cloned().unwrap_or(Value::Null);
        self.advanced_active = adv.get("active").is_some_and(render::php_truthy);
        self.advanced = adv.get("fields").and_then(Value::as_array).cloned().unwrap_or_default();
        self.search_history = strings(blob.get("searchHistory"));
    }

    /// A coluna da data rapida em vigor (a salva, senao a da config, senao `created_at`).
    pub fn quick_date_column_name(&self) -> &str {
        &self.quick_date_column
    }

    fn configured_quick_column(&self) -> String {
        self.cfg.key("quickDateColumn").map(scalar_text).filter(|s| !s.is_empty()).unwrap_or_else(|| "created_at".into())
    }

    /// `initFormDataColumns`: a visibilidade padrao de cada coluna, com a escolha salva por cima.
    fn init_columns(&mut self) {
        let mut merged = Map::new();
        for c in &self.cfg.cols {
            merged.insert(c.field.clone(), Value::Bool(c.visible));
        }
        for (field, visible) in &self.columns {
            merged.insert(field.clone(), visible.clone());
        }
        self.columns = merged;
    }

    fn forget_listing_state(&mut self) {
        self.search.clear();
        self.filters.clear();
        self.operators.clear();
        self.date_ranges.clear();
        self.date_operators.clear();
        self.quick_date.clear();
        self.trashed = false;
        self.advanced_active = false;
        self.advanced.clear();
        self.page = 1;
    }

    /// O registro no formato 2.3.0 do PHP.
    fn blob(&self) -> Value {
        let mut ui = json!({ "actionsCollapsed": self.actions_collapsed });
        if self.charts_hidden {
            ui["chartsHidden"] = json!(true);
        }
        json!({
            "_version": prefs::VERSION,
            "_lastModified": laravel::now().strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
            "company": self.company,
            "table": {
                "orderBy": self.sort,
                "direction": self.direction,
                "perPage": self.per_page,
                "columns": self.column_order,
                "currentPage": self.page.max(1),
            },
            "filters": {
                "lastUsed": php_array_filter(&self.filters),
                "operators": self.operators,
                "dateRanges": php_array_filter(&self.date_ranges),
                "dateRangeOperators": self.date_operators,
                "saved": self.saved_filters,
                "customFilter": [],
                "quickDate": self.quick_date,
                "quickDateColumn": self.quick_date_column,
                "search": self.search,
                "sdFilterLabels": self.sd_filter_labels,
            },
            "columns": self.columns,
            "columnWidths": self.column_widths,
            "columnOrder": self.column_order,
            "viewMode": self.view_mode,
            "viewDensity": self.view_density,
            "searchHistory": self.search_history.iter().take(20).collect::<Vec<_>>(),
            "advancedSearch": { "active": self.advanced_active, "fields": self.advanced },
            "ui": ui,
            "export": null,
        })
    }

    /// Grava as preferencias quando o pedido pediu para lembrar.
    pub async fn save_preferences(&self) -> laravel::Result<()> {
        if self.remember {
            prefs::save(self.user.as_ref(), &self.prefs_key, self.blob()).await?;
        }
        Ok(())
    }

    // ── O que a pessoa pediu (applyState) ───────────────────────────────────

    /// Aplica o estado da listagem de um pedido: cada valor passa pela regra que
    /// o valida quando o Livewire atualiza a mesma propriedade. Grava uma vez no fim
    /// (com `remember`).
    pub async fn apply_state(&mut self, input: &Value) -> laravel::Result<()> {
        self.apply_state_now(input);
        self.save_preferences().await
    }

    fn apply_state_now(&mut self, input: &Value) {
        let Some(input) = input.as_object() else { return };
        let scalar = |v: &Value| matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_));

        if let Some(v) = input.get("per_page").filter(|v| php::value_is_numeric(v)) {
            self.per_page = php::float_of(v) as i64;
            self.page = 1;
        }
        if let Some(Value::String(s)) = input.get("sort") {
            self.sort = if self.sort_allowed(s) { s.clone() } else { self.default_sort().0 };
            self.page = 1;
        }
        if let Some(Value::String(d)) = input.get("direction") {
            self.direction = if d.eq_ignore_ascii_case("ASC") { "ASC".into() } else { "DESC".into() };
            self.page = 1;
        }
        if let Some(v) = input.get("search").filter(|v| scalar(v)) {
            self.search = scalar_text(v).trim().to_owned();
            self.page = 1;
        }
        // Um painel limpo chega como valor vazio, nao como mapa.
        if input.contains_key("operators") {
            self.operators = object(input.get("operators"));
        }
        if input.contains_key("date_operators") {
            self.date_operators = object(input.get("date_operators"));
        }
        if input.contains_key("filters") {
            self.filters = object(input.get("filters"));
            // Mexer no painel descarta os filtros do link.
            self.url_filters.clear();
            self.page = 1;
        }
        if input.contains_key("date_ranges") {
            self.date_ranges = object(input.get("date_ranges"));
            self.url_filters.clear();
            self.page = 1;
        }
        if let Some(Value::String(q)) = input.get("quick_date") {
            self.quick_date = q.clone();
            self.page = 1;
        }
        if let Some(Value::String(key)) = input.get("tab").filter(|v| v.as_str() != Some(self.tab.as_str())) {
            // Uma aba desconhecida e "todas".
            self.tab = if self.tabs.iter().any(|t| t.key == *key) { key.clone() } else { String::new() };
            self.page = 1;
        }
        if let Some(chosen) = input.get("charts") {
            self.chart_filters = self
                .charts
                .iter()
                .filter_map(|c| chosen.get(&c.key).filter(|v| v.as_str().is_some_and(|v| c.accepts(v))).map(|v| (c.key.clone(), v.clone())))
                .collect();
            self.page = 1;
        }
        // A lixeira so onde a tela a oferece (toggleTrashed recusa).
        if input.get("trashed").is_some_and(|v| config::truthy_filter(Some(v))) && !self.trashed && self.cfg.allows("restore") {
            self.trashed = true;
            self.page = 1;
        }
        if input.contains_key("advanced") {
            let rows = input.get("advanced").and_then(Value::as_array).cloned().unwrap_or_default();
            self.apply_advanced(&rows);
        }
        if input.contains_key("f") {
            let allowed = self.url_filter_fields();
            self.url_filters = filters::capture_url_filters(input.get("f").unwrap_or(&Value::Null), &allowed);
        }
        if input.get("search").is_some() && !self.search.is_empty() {
            let term = self.search.clone();
            self.add_to_history(&term);
        }
        if let Some(p) = input.get("page").filter(|v| php::value_is_numeric(v)) {
            self.page = (php::float_of(p) as i64).max(1) as u64;
        }
    }

    fn apply_advanced(&mut self, rows: &[Value]) {
        self.advanced.clear();
        for row in rows.iter().take(ADVANCED_MAX_ROWS) {
            let Some(row) = row.as_object() else { continue };
            let Some(field) = row.get("field").and_then(Value::as_str) else { continue };
            let op = row.get("operator").and_then(Value::as_str).map_or_else(|| "=".to_owned(), |o| o.trim().to_uppercase());
            let value = row.get("value").cloned().unwrap_or(Value::Null);
            let logic = if row.get("logic").and_then(Value::as_str).is_some_and(|l| l.eq_ignore_ascii_case("OR")) { "OR" } else { "AND" };
            let scalar = matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_));
            if !ADVANCED_OPERATORS.contains(&op.as_str()) || !scalar || scalar_text(&value).trim().is_empty() || !self.field_is_filterable(field) {
                continue;
            }
            self.advanced.push(json!({ "field": field, "operator": op, "value": scalar_text(&value), "logic": logic }));
        }
        self.advanced_active = !self.advanced.is_empty();
    }

    fn add_to_history(&mut self, term: &str) {
        let term = term.trim().to_owned();
        if term.is_empty() {
            return;
        }
        self.search_history.retain(|t| *t != term);
        self.search_history.insert(0, term);
        self.search_history.truncate(10);
    }

    /// O estado em vigor: o que o cliente espelha nos controles.
    pub fn state(&self) -> Value {
        let advanced: Vec<Value> = if self.advanced_active {
            self.advanced
                .iter()
                .filter_map(Value::as_object)
                .map(|row| {
                    json!({
                        "field": row.get("field").map(scalar_text).unwrap_or_default(),
                        "operator": row.get("operator").map_or_else(|| "=".to_owned(), scalar_text),
                        "value": row.get("value").map(scalar_text).unwrap_or_default(),
                        "logic": if row.get("logic").map(scalar_text).as_deref() == Some("OR") { "OR" } else { "AND" },
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut state = json!({
            "page": self.page,
            "per_page": self.safe_per_page(),
            "sort": self.sort,
            "direction": self.direction,
            "search": self.search,
            "filters": non_empty_entries(&self.filters),
            "operators": self.operators,
            "date_ranges": non_empty_entries(&self.date_ranges),
            "date_operators": self.date_operators,
            "quick_date": self.quick_date,
            "trashed": self.trashed,
            "advanced": advanced,
            "f": self.url_filters,
        });
        if !self.tabs.is_empty() {
            state["tab"] = json!(self.tab);
        }
        if !self.charts.is_empty() {
            state["charts"] = json!(self.chart_filters);
        }
        state
    }

    // ── As abas ─────────────────────────────────────────────────────────────

    /// As abas que esta pessoa pode ver. Uma sobre uma coluna que ela nao le fica de fora: o
    /// numero contaria sobre a coluna.
    async fn read_tabs(&mut self) -> laravel::Result<()> {
        let config: Vec<Value> = listing_tabs::items(self.cfg.key("tabs")).into_iter().cloned().collect();
        'tabs: for item in config {
            let named = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_owned();
            if listing_tabs::problem(&item).is_some() || self.tabs.iter().any(|t| t.key == named("key")) {
                continue;
            }
            let mut found = Vec::new();
            for filter in listing_tabs::items(item.get("filters")) {
                let field = filter.get("field").and_then(Value::as_str).unwrap_or_default().to_owned();
                if self.cfg.is_hidden(&field) || self.cfg.denied.contains(&field) {
                    continue 'tabs;
                }
                let source = self.cfg.find(&field).and_then(Col::source).unwrap_or(field);
                let mut ctx = Ctx { table: &self.cfg.table, catalog: &mut self.catalog, relations: None, joined: &self.joined };
                let Some((name, kind)) = ctx.column(&source).await? else { continue 'tabs };
                found.push(TabFilter { op: listing_tabs::operator(filter), values: listing_tabs::values(filter), name, kind });
            }
            self.tabs.push(ListingTab {
                key: named("key"),
                label: named("label"),
                icon: Some(named("icon")).filter(|i| !i.is_empty()),
                color: Some(named("color")).filter(|c| listing_tabs::COLORS.contains(&c.as_str())),
                filters: found,
            });
        }
        Ok(())
    }

    fn tab_condition(&self, tab: &ListingTab) -> Condition {
        tab.condition(&self.user.as_ref().map(scalar_text).unwrap_or_default())
    }

    /// Quantas linhas cada aba lista, "todas" na chave vazia, numa consulta so.
    async fn tab_counts(&mut self) -> laravel::Result<Option<Value>> {
        if self.tabs.is_empty() {
            return Ok(None);
        }
        let base = self.filtered_query().await?;
        let tabs: Vec<(String, Condition)> = self.tabs.iter().map(|t| (t.key.clone(), self.tab_condition(t))).collect();
        let mut counts = Map::new();
        if self.group_by().is_some() || (self.distinct && !self.joins.is_empty()) {
            counts.insert(String::new(), json!(self.ordered(base.clone()).await?.count().await?));
            for (key, condition) in tabs {
                counts.insert(key, json!(self.ordered(base.clone().filter(condition)).await?.count().await?));
            }
            return Ok(Some(Value::Object(counts)));
        }
        let mut select = vec![col("*").count().alias("n")];
        for (i, (_, condition)) in tabs.iter().enumerate() {
            select.push(db::expr(db::raw!("sum(case when {condition} then 1 else 0 end)")).alias(format!("t{i}").as_str()));
        }
        let row = base.unordered().select(select).first::<JsonRow>().await?.map(|JsonRow(r)| r).unwrap_or_default();
        let number = |name: &str| json!(row.get(name).map_or(0, |v| php::float_of(v) as i64));
        counts.insert(String::new(), number("n"));
        for (i, (key, _)) in tabs.into_iter().enumerate() {
            counts.insert(key, number(&format!("t{i}")));
        }
        Ok(Some(Value::Object(counts)))
    }

    // ── Os graficos ─────────────────────────────────────────────────────────

    /// Os graficos que esta pessoa pode ver: fica de fora um sobre uma coluna que ela nao le, ou
    /// que o banco nao tem.
    async fn read_charts(&mut self) -> laravel::Result<()> {
        let config: Vec<Value> = listing_tabs::items(self.cfg.key("charts")).into_iter().cloned().collect();
        for item in config {
            let named = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
            if listing_charts::problem(&item).is_some() || self.charts.iter().any(|c| c.key == named("key")) {
                continue;
            }
            let mut widget: Map<String, Value> = Map::new();
            widget.insert("label".into(), json!(named("label").trim()));
            for key in ["type", "style", "aggregate", "format", "color", "group", "days", "limit"] {
                if let Some(value) = item.get(key).filter(|v| !v.is_null()) {
                    widget.insert(key.into(), value.clone());
                }
            }
            let mut cents = false;
            if !matches!(named("aggregate").as_str(), "" | "count") {
                let Some((field, _)) = self.chart_column(&named("field")).await? else { continue };
                widget.insert("field".into(), json!(field));
                cents = self.cfg.find(&named("field")).is_some_and(Col::cents);
            }
            let (found, relation) = if named("type") == "trend" {
                let field = Some(named("date_field")).filter(|f| !f.is_empty()).unwrap_or_else(|| "created_at".into());
                (self.chart_column(&field).await?, None)
            } else if named("group_by").contains('.') {
                match self.chart_relation(&named("group_by")).await? {
                    Some((hop, column, kind)) => (Some((column, kind)), Some(hop)),
                    None => (None, None),
                }
            } else {
                (self.chart_column(&named("group_by")).await?, None)
            };
            let Some((column, kind)) = found else { continue };
            if named("type") == "trend" {
                widget.insert("date_field".into(), json!(column));
            } else {
                widget.insert("labels".into(), Value::Object(self.chart_labels(&item, relation.is_none() && kind == "boolean")));
            }
            self.charts.push(ListingChart { key: named("key"), widget, column, kind, relation, cents });
        }
        Ok(())
    }

    async fn chart_column(&mut self, field: &str) -> laravel::Result<Option<(String, String)>> {
        if self.cfg.is_hidden(field) || self.cfg.denied.iter().any(|d| d == field) {
            return Ok(None);
        }
        let source = self.cfg.find(field).and_then(Col::source).unwrap_or_else(|| field.to_owned());
        Ctx { table: &self.cfg.table, catalog: &mut self.catalog, relations: None, joined: &self.joined }.column(&source).await
    }

    /// `relacao.coluna`: um belongsTo da tabela, com nenhuma das colunas negada a pessoa.
    async fn chart_relation(&mut self, path: &str) -> laravel::Result<Option<(relations::Hop, String, String)>> {
        let (name, column) = path.split_once('.').unwrap_or_default();
        let hops = relations::resolve(&mut self.catalog, &self.cfg.table, name, self.cfg.raw.get("relations")).await?;
        let Some(hop) = hops.and_then(|h| h.into_iter().next()).filter(|h| h.belongs_to) else { return Ok(None) };
        let hidden = self.cfg.is_hidden(&hop.parent_key) || config::HIDDEN.contains(&column) || screens::hidden_columns(&hop.table).iter().any(|c| c == column);
        let denied = self.cfg.denied.iter().any(|d| d == path || *d == hop.parent_key || self.cfg.find(d).is_some_and(|c| c.text("colsRelacao") == name));
        if hidden || denied {
            return Ok(None);
        }
        Ok(self.catalog.column_type(&hop.table, column).await?.map(|kind| (hop, column.to_owned(), kind)))
    }

    /// Como os valores se chamam: os `labels` do grafico, depois as opcoes da coluna, e sim e nao
    /// numa de verdadeiro ou falso.
    fn chart_labels(&self, chart: &Value, boolean: bool) -> Map<String, Value> {
        let mut names = listing_charts::labels(chart);
        let col = chart.get("group_by").and_then(Value::as_str).and_then(|field| self.cfg.find(field));
        for (label, value) in col.and_then(|c| c.options.as_ref()).into_iter().flatten() {
            names.entry(value.clone()).or_insert_with(|| json!(label));
        }
        if boolean || col.is_some_and(|c| c.kind == "boolean") {
            names.entry("1").or_insert_with(|| json!(crate::lang::t("bool_yes")));
            names.entry("0").or_insert_with(|| json!(crate::lang::t("bool_no")));
        }
        names
    }

    pub fn has_charts(&self) -> bool {
        !self.charts.is_empty()
    }

    pub async fn charts(&mut self) -> laravel::Result<Vec<Value>> {
        let mut out = Vec::new();
        for chart in self.charts.clone() {
            self.without_chart = Some(chart.key.clone());
            let query = self.base_query().await;
            self.without_chart = None;
            let mut query = query?;
            if self.distinct && !self.joins.is_empty() {
                query = listing_charts::one_row_each(&self.cfg.table, query);
            }
            let mut drawn = crate::dashboard::chart(&chart, &self.cfg.table, query, self.catalog.clone()).await;
            let selected = self.chart_filters.get(&chart.key).and_then(Value::as_str);
            drawn.insert("style".into(), json!(chart.style()));
            drawn.insert("selected".into(), selected.map_or(Value::Null, |v| json!({ "value": v, "label": chart.value_label(v) })));
            out.push(Value::Object(drawn));
        }
        Ok(out)
    }

    pub fn safe_per_page(&self) -> u64 {
        self.per_page.clamp(1, MAX_PER_PAGE) as u64
    }

    // ── Colunas, ordem e o que e filtravel ──────────────────────────────────

    /// Os campos que o mapa de visibilidade pode nomear (sem acoes e sem os escondidos).
    fn known_fields(&self) -> Vec<String> {
        self.cfg.cols.iter().map(|c| c.field.clone()).filter(|f| !self.cfg.is_hidden(f) && !self.cfg.denied.contains(f)).collect()
    }

    /// `getVisibleColumns`: a visibilidade e a ordem da pessoa.
    pub fn visible_columns(&self) -> Vec<&Col> {
        let mut cols: Vec<&Col> = self
            .cfg
            .cols
            .iter()
            .filter(|c| !self.cfg.is_hidden(&c.field) && !self.cfg.denied.contains(&c.field))
            .filter(|c| self.columns.get(&c.field).is_none_or(|v| render::php_truthy(v)))
            .collect();
        if !self.column_order.is_empty() {
            let mut ordered = Vec::new();
            for field in &self.column_order {
                if let Some(at) = cols.iter().position(|c| c.field == *field) {
                    ordered.push(cols.remove(at));
                }
            }
            ordered.extend(cols);
            cols = ordered;
        }
        cols
    }

    /// O `sortBy` de uma coluna (colsOrderBy, senao o campo); None quando o banco nao ordena por ela.
    fn sort_by(&self, c: &Col) -> Option<String> {
        if !c.sortable || self.cfg.denied.contains(&c.field) {
            return None;
        }
        let order_by = c.get("colsOrderBy").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let target = order_by.map_or_else(|| c.field.clone(), str::to_owned);
        let db_sortable = c.real || c.source().is_some() || c.relation().is_some() || order_by.is_some_and(|o| self.cfg.has_column(o));
        db_sortable.then_some(target)
    }

    /// A lista que guarda o `sort` (sortColumnIsAllowed): `id` ou um `sortBy` visivel.
    fn sort_allowed(&self, column: &str) -> bool {
        if self.cfg.is_hidden(column) {
            return false;
        }
        column == "id" || self.visible_columns().iter().any(|c| self.sort_by(c).as_deref() == Some(column))
    }

    /// `fieldIsFilterable`: uma coluna da config, nunca um atributo escondido.
    fn field_is_filterable(&self, field: &str) -> bool {
        !self.cfg.is_hidden(field) && !self.cfg.denied.iter().any(|d| d == field) && self.cfg.find(field).is_some()
    }

    /// `allowedFilterFields`: as colunas filtraveis e os campos dos customFilters.
    fn url_filter_fields(&self) -> Vec<String> {
        let mut fields: Vec<String> = self.cfg.cols.iter().filter(|c| c.filterable).map(|c| c.field.clone()).collect();
        for cf in self.custom_config() {
            for key in ["field", "colRelation"] {
                let v = cf.get(key).map(scalar_text).unwrap_or_default();
                if !v.is_empty() && !fields.contains(&v) {
                    fields.push(v);
                }
            }
        }
        // O proprio registro: e o que o link de uma relacao abre (`colsRelacaoLink`).
        if !fields.iter().any(|f| f == "id") && self.cfg.has_column("id") {
            fields.push("id".into());
        }
        fields.retain(|f| !self.cfg.is_hidden(f) && !self.cfg.denied.contains(f));
        fields
    }

    fn custom_config(&self) -> Vec<Value> {
        self.cfg.key("customFilters").and_then(Value::as_array).cloned().unwrap_or_default()
    }

    // ── JOINs da config (CrudJoins, com a lista do banco) ───────────────────

    async fn validate_joins(&mut self) -> laravel::Result<()> {
        let joins = self.cfg.key("joins").and_then(Value::as_array).cloned().unwrap_or_default();
        let main = self.cfg.table.clone();
        for join in joins {
            let text = |k: &str| join.get(k).map(scalar_text).unwrap_or_default().trim().to_owned();
            let (table, first, second) = (text("table"), text("first"), text("second"));
            if table.is_empty() || self.joined.contains(&table) || table == main || !self.catalog.has_table(&table).await? {
                continue;
            }
            let mut known = vec![main.clone(), table.clone()];
            known.extend(self.joined.iter().cloned());
            let mut ok = true;
            for side in [&first, &second] {
                ok &= match side.split_once('.') {
                    Some((t, c)) if is_safe(side) && known.contains(&t.to_owned()) => self.catalog.has_column(t, c).await?,
                    _ => false,
                };
            }
            if !ok {
                continue;
            }
            let mut select = Vec::new();
            for sel in join.get("select").and_then(Value::as_array).into_iter().flatten() {
                let column = sel.get("column").map(scalar_text).unwrap_or_default();
                let alias = sel.get("alias").map(scalar_text).unwrap_or_default();
                if let Some((t, c)) = column.split_once('.') {
                    if is_safe(&column) && is_plain(&alias) && known.contains(&t.to_owned()) && self.catalog.has_column(t, c).await? {
                        select.push((column.clone(), alias));
                    }
                }
            }
            self.distinct |= join.get("distinct").is_some_and(render::php_truthy);
            self.joined.push(table.clone());
            self.joins.push(Join { inner: text("type").eq_ignore_ascii_case("inner"), table, first, second, select });
        }
        Ok(())
    }

    // ── A consulta (buildBaseQuery) ─────────────────────────────────────────

    /// A consulta filtrada (lixeira, busca, filtros, intervalos, data rapida, customFilters,
    /// filtros do link), sem ordem nem pagina: a mesma da listagem, dos totais e da selecao.
    pub async fn base_query(&mut self) -> laravel::Result<db::Builder> {
        let query = self.filtered_query().await?;
        Ok(match self.tabs.iter().find(|t| t.key == self.tab) {
            Some(tab) => query.filter(self.tab_condition(tab)),
            None => query,
        })
    }

    /// A `base_query` sem a aba ativa.
    async fn filtered_query(&mut self) -> laravel::Result<db::Builder> {
        let table = self.cfg.table.clone();
        let mut query = db::table(table.as_str());
        if !self.joins.is_empty() {
            let mut select = vec![col(format!("{table}.*")).alias_star()];
            for join in &self.joins {
                let on = col(&join.first).eq(col(&join.second));
                query = if join.inner { query.join(join.table.as_str(), on) } else { query.left_join(join.table.as_str(), on) };
                for (column, alias) in &join.select {
                    select.push(col(column).alias(alias.as_str()));
                }
            }
            query = query.select(select);
            if self.distinct {
                query = query.distinct();
            }
        }

        // O escopo da empresa ativa (companyFilter): so as linhas dela.
        if let Some((field, company)) = &self.scope {
            query = query.filter(col(format!("{table}.{field}")).eq(*company));
        }
        // Os filtros travados (master/detail): em toda consulta, imunes a "limpar filtros".
        if let Some(locked) = crate::details::locked_condition(&self.screen, &self.cfg, true) {
            query = query.filter(locked);
        }
        if self.cfg.soft_deletes() {
            let deleted = col(format!("{table}.deleted_at"));
            query = query.filter(if self.trashed && self.cfg.allows("restore") { deleted.is_not_null() } else { deleted.is_null() });
        }

        for condition in self.conditions().await? {
            query = query.filter(condition);
        }
        // As barras ligadas dos graficos.
        for chart in self.charts.iter().filter(|c| self.without_chart.as_ref() != Some(&c.key)) {
            if let Some(value) = self.chart_filters.get(&chart.key).and_then(Value::as_str) {
                query = query.filter(chart.condition(&table, value));
            }
        }
        Ok(query)
    }

    async fn conditions(&mut self) -> laravel::Result<Vec<Condition>> {
        let search = self.search_filters().await?;
        let active = self.active_filters().await?;
        let cents = self.cents_range_filters();
        let ranges = self.date_range_filters();
        let custom = {
            let config: Vec<Value> = self
                .custom_config()
                .into_iter()
                .filter(|cf| !self.url_filters.contains_key(&cf.get("field").map(scalar_text).unwrap_or_default()))
                .collect();
            filters::custom_filters(&config, &self.filters)
        };
        let url = {
            let cfg = &self.cfg;
            let links = |f: &String| cfg.find(f).is_some_and(crate::links::is);
            let captured = self.url_filters.iter().filter(|(f, _)| !links(f)).map(|(f, v)| (f.clone(), v.clone())).collect();
            filters::url_filters(&captured, |f| cfg.find(f).cloned())
        };
        let quick = self.quick_date_condition().await?;
        let links = self.link_conditions().await?;

        let mut ctx = Ctx { table: &self.cfg.table, catalog: &mut self.catalog, relations: self.cfg.raw.get("relations"), joined: &self.joined };
        let mut out = Vec::new();
        for group in [&search, &active, &cents, &ranges, &custom, &url] {
            out.extend(filters::conditions(&mut ctx, group).await?);
        }
        out.extend(links);
        out.extend(quick);
        Ok(out)
    }

    /// Os filtros sobre os vinculos (`colsTipo: manytomany`).
    async fn link_conditions(&mut self) -> laravel::Result<Vec<Condition>> {
        let mut out = Vec::new();
        let cols: Vec<Col> = self.cfg.cols.iter().filter(|c| crate::links::is(c) && self.field_is_filterable(&c.field)).cloned().collect();
        for c in &cols {
            let link = self.url_filters.get(&c.field);
            let op = link.and_then(|l| l.get("op")).or_else(|| self.operators.get(&c.field)).map(scalar_text).unwrap_or_default();
            let value = match link {
                Some(link) => link.get("val"),
                None => self.filters.get(&c.field),
            };
            out.extend(crate::links::condition(&mut self.catalog, &self.cfg.table, c, &op, value.unwrap_or(&Value::Null)).await?);
        }
        Ok(out)
    }

    /// `searchTargets`: onde a coluna e buscada como texto, so em colunas reais.
    async fn search_targets(&mut self, c: &Col, ignore_searchable: bool) -> laravel::Result<Vec<(Option<String>, String)>> {
        if !ignore_searchable && !c.searchable() {
            return Ok(Vec::new());
        }
        if let Some((relation, shown)) = c.relation() {
            let candidates: Vec<String> = match c.get("colsRelacaoBusca") {
                Some(Value::Array(items)) => items.iter().map(scalar_text).collect(),
                Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
                _ => vec![shown],
            };
            let mut targets = Vec::new();
            for candidate in candidates {
                let mut parts: Vec<&str> = candidate.split('.').filter(|p| !p.is_empty()).collect();
                let Some(column) = parts.pop() else { continue };
                let path = std::iter::once(relation.as_str()).chain(parts).collect::<Vec<_>>().join(".");
                let table = self.cfg.table.clone();
                let Some(hops) = relations::resolve(&mut self.catalog, &table, &path, self.cfg.raw.get("relations")).await? else { continue };
                let last = hops.last().map(|h| h.table.clone()).unwrap_or_default();
                if is_plain(column) && self.catalog.has_column(&last, column).await? {
                    targets.push((Some(path), column.to_owned()));
                }
            }
            return Ok(targets);
        }
        if let Some(source) = c.source() {
            return Ok(if is_safe(&source) { vec![(None, source)] } else { Vec::new() });
        }
        Ok(if c.real { vec![(None, c.field.clone())] } else { Vec::new() })
    }

    /// A busca global: OU entre as colunas de texto e as relacoes.
    ///
    /// Nenhum indice atende um OU que tambem procura em outra tabela: a busca le todas as
    /// linhas, e ai `lower()` com `like` custa menos que `ilike`. So nesta tabela, continua o
    /// `ilike`, que um indice `pg_trgm` atende.
    async fn search_filters(&mut self) -> laravel::Result<Vec<Filter>> {
        if self.search.is_empty() {
            return Ok(Vec::new());
        }
        let cols: Vec<Col> = self.cfg.cols.iter().filter(|c| !self.cfg.is_hidden(&c.field)).cloned().collect();
        let mut out = Vec::new();
        let mut fold = false;
        for c in cols {
            let targets = self.search_targets(&c, false).await?;
            let textual = matches!(c.kind.as_str(), "text" | "select" | "textarea" | "richtext" | "email" | "tel" | "url");
            if targets.is_empty() || !(c.relation().is_some() || textual) {
                continue;
            }
            fold |= targets.iter().any(|(path, _)| path.is_some());
            let value = filters::masked_search_value(&c, &self.search);
            out.push(Filter::new(Target::AnyOf(targets), Value::String(value), "LIKE", Kind::Text).or(true));
        }
        for filter in &mut out {
            filter.fold = fold;
        }
        Ok(out)
    }

    /// `buildActiveFilters`: os filtros do painel e a busca avancada.
    async fn active_filters(&mut self) -> laravel::Result<Vec<Filter>> {
        let mut fields: Vec<String> = self.filters.keys().cloned().collect();
        for key in self.operators.keys() {
            if !fields.contains(key) {
                fields.push(key.clone());
            }
        }
        let custom: Vec<String> = self.custom_config().iter().filter_map(|cf| cf.get("field").map(scalar_text)).collect();
        let mut out = Vec::new();

        for field in fields {
            if !self.field_is_filterable(&field) || self.url_filters.contains_key(&field) || custom.contains(&field) {
                continue;
            }
            let Some(c) = self.cfg.find(&field).filter(|c| !crate::links::is(c)).cloned() else { continue };
            let mut value = self.filters.get(&field).cloned().unwrap_or(Value::Null);
            let mut op = self.operators.get(&field).and_then(Value::as_str).map(str::to_owned).filter(|o| !o.trim().is_empty());

            if value.as_str() == Some(FILTER_EMPTY) || value.as_str() == Some(FILTER_FILLED) {
                op = Some(if value.as_str() == Some(FILTER_EMPTY) { "IS NULL" } else { "IS NOT NULL" }.into());
                value = Value::Null;
            }
            let is_null = op.as_deref().is_some_and(filters::is_null_op);
            if !is_null && (value.is_null() || value.as_str() == Some("")) {
                continue;
            }
            let source = c.source();

            if is_null {
                let target = source.clone().unwrap_or_else(|| field.clone());
                let mut f = Filter::new(Target::Column(target), Value::Null, op.as_deref().unwrap_or("IS NULL"), Kind::Text);
                f.blank = source.is_none() && c.real && c.is_text();
                out.push(f);
                continue;
            }

            // "entre" (1.64.1): [de, ate], cada lado pode faltar.
            if op.as_deref().is_some_and(|o| o.trim().eq_ignore_ascii_case("BETWEEN")) {
                let pair = match &value {
                    Value::Array(a) => a.clone(),
                    // `{from, to}` (ou qualquer par com chaves): os valores na ordem, o array_values do PHP.
                    Value::Object(o) => o.values().cloned().collect(),
                    other => vec![other.clone(), Value::String(String::new())],
                };
                let bound = |v: Option<&Value>| -> Option<Value> {
                    let text = v.map(scalar_text).unwrap_or_default().trim().to_owned();
                    if text.is_empty() {
                        return None;
                    }
                    if c.cents() {
                        return crate::mask::to_cents_text(&text, &c.text("colsRendererCurrency")).map(Value::from);
                    }
                    php::is_numeric(&text).then(|| Value::String(text))
                };
                let (from, to) = (bound(pair.first()), bound(pair.get(1)));
                if (from.is_none() && to.is_none()) || (source.is_none() && !c.real) {
                    continue;
                }
                let target = source.clone().unwrap_or_else(|| field.clone());
                if let Some(v) = from {
                    out.push(Filter::new(Target::Column(target.clone()), v, ">=", Kind::Number));
                }
                if let Some(v) = to {
                    out.push(Filter::new(Target::Column(target), v, "<=", Kind::Number));
                }
                continue;
            }

            // Varios valores (colsFilterMultiple, 1.63.0): IN, ou NOT IN com "diferente".
            if let Value::Array(items) = &value {
                let list = filter_value_list(items);
                if list.is_empty() {
                    continue;
                }
                if !c.multiple() {
                    value = Value::String(list[0].clone());
                } else {
                    let in_op = if matches!(op.as_deref(), Some("!=" | "<>" | "NOT IN")) { "NOT IN" } else { "IN" };
                    let list: Vec<Value> = list.into_iter().map(Value::String).collect();
                    match c.relation() {
                        Some((rel, _)) if rel.contains('.') => {
                            let key = c.get("colsSDValor").map(scalar_text).filter(|s| !s.is_empty()).unwrap_or_else(|| "id".into());
                            out.push(Filter::new(Target::Through { path: rel, column: key }, Value::Array(list), in_op, Kind::Relation));
                        }
                        _ => {
                            if source.is_none() && !c.real {
                                continue;
                            }
                            let target = source.clone().unwrap_or_else(|| field.clone());
                            out.push(Filter::new(Target::Column(target), Value::Array(list), in_op, Kind::Array));
                        }
                    }
                    continue;
                }
            }

            // Coluna de relacao: um numero e o id (a FK); um texto busca na relacao.
            if let Some((rel, shown)) = c.relation() {
                if php::value_is_numeric(&value) {
                    let id_op = match op.as_deref() {
                        Some(o @ ("=" | "!=" | "<>")) => o.to_owned(),
                        _ => "=".to_owned(),
                    };
                    if rel.contains('.') {
                        let key = c.get("colsSDValor").map(scalar_text).filter(|s| !s.is_empty()).unwrap_or_else(|| "id".into());
                        out.push(Filter::new(Target::Through { path: rel, column: key }, value, &id_op, Kind::Relation));
                    } else {
                        let fk = if c.real {
                            Some(field.clone())
                        } else {
                            let table = self.cfg.table.clone();
                            relations::resolve(&mut self.catalog, &table, &rel, self.cfg.raw.get("relations"))
                                .await?
                                .and_then(|h| h.first().filter(|h| h.belongs_to).map(|h| h.parent_key.clone()))
                        };
                        if let Some(fk) = fk {
                            out.push(Filter::new(Target::Column(fk), value, &id_op, Kind::Number));
                        }
                    }
                } else {
                    let rel_op = match op.as_deref().map(str::to_uppercase) {
                        Some(o) if ["=", "!=", "LIKE", "NOT LIKE"].contains(&o.as_str()) => o,
                        _ => "LIKE".to_owned(),
                    };
                    let targets = self.search_targets(&c, true).await?;
                    if targets.is_empty() {
                        continue;
                    }
                    let single = targets.len() == 1 && targets[0] == (Some(rel.clone()), shown.clone());
                    let target = if single { Target::Through { path: rel, column: shown } } else { Target::AnyOf(targets) };
                    out.push(Filter::new(target, value, &rel_op, Kind::Relation));
                }
                continue;
            }

            // Coluna simples.
            if source.is_none() && !c.real {
                continue;
            }
            let target = source.clone().unwrap_or_else(|| field.clone());
            if c.cents() {
                let Some(cents) = crate::mask::to_cents(&value, &c.text("colsRendererCurrency")) else { continue };
                let op = match op.as_deref() {
                    Some(o @ ("=" | "!=" | "<>" | ">" | ">=" | "<" | "<=")) => o.to_owned(),
                    _ => "=".into(),
                };
                out.push(Filter::new(Target::Column(target), Value::from(cents), &op, Kind::Number));
                continue;
            }
            if let Value::String(s) = &value {
                value = Value::String(filters::masked_search_value(&c, s));
            }
            let is_select = c.kind == "select";
            let is_text_col = matches!(c.kind.as_str(), "text" | "textarea" | "richtext" | "email" | "tel" | "url");
            // Uma coluna number e filtro de numero (PHP 1.67.6): "4,5" era inferido como texto.
            let kind = if is_text_col {
                Kind::Text
            } else if c.kind == "number" && !value.is_array() {
                Kind::Number
            } else {
                filters::infer_kind(&field, &value)
            };
            let auto_op = match &value {
                Value::String(s) if !is_select && (if is_text_col { !s.is_empty() } else { s.len() > 1 && kind == Kind::Text }) => "LIKE",
                _ => "=",
            };
            out.push(Filter::new(Target::Column(target), value, op.as_deref().unwrap_or(auto_op), kind));
        }

        // Busca avancada.
        if self.advanced_active {
            for row in self.advanced.clone() {
                let field = row.get("field").map(scalar_text).unwrap_or_default();
                let op = row.get("operator").map_or_else(|| "=".to_owned(), scalar_text);
                let value = row.get("value").cloned().unwrap_or(Value::Null);
                let or = row.get("logic").map(scalar_text).as_deref() == Some("OR");
                if field.is_empty() || filters::empty_value(&value) || !self.field_is_filterable(&field) || self.cfg.find(&field).is_some_and(crate::links::is) {
                    continue;
                }
                if let Some(c) = self.cfg.find(&field).filter(|c| c.cents()) {
                    let Some(cents) = crate::mask::to_cents(&value, &c.text("colsRendererCurrency")) else { continue };
                    let op = if ["=", "!=", "<>", ">", ">=", "<", "<="].contains(&op.as_str()) { op } else { "=".into() };
                    out.push(Filter::new(Target::Column(field), Value::from(cents), &op, Kind::Number).or(or));
                    continue;
                }
                let kind = filters::infer_kind(&field, &value);
                out.push(Filter::new(Target::Column(field), value, &op, kind).or(or));
            }
        }
        Ok(out)
    }

    /// Os intervalos que entram (`dateRanges`): so de campos filtraveis, sem um "vazio" no proprio campo.
    fn usable_ranges(&self) -> Map<String, Value> {
        self.date_ranges
            .iter()
            .filter(|(key, _)| {
                let field = base_field(key);
                let null = self.operators.get(&field).and_then(Value::as_str).is_some_and(filters::is_null_op);
                !null && self.field_is_filterable(&field)
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Um intervalo de/ate numa coluna em centavos e em reais, numerico (1.62.0).
    fn cents_range_filters(&self) -> Vec<Filter> {
        let mut out = Vec::new();
        for (key, raw) in self.usable_ranges() {
            if filters::empty_value(&raw) {
                continue;
            }
            let field = base_field(&key);
            let Some(c) = self.cfg.find(&field).filter(|c| c.cents()) else { continue };
            let Some(cents) = crate::mask::to_cents(&raw, &c.text("colsRendererCurrency")) else { continue };
            let lower = key.ends_with("_start") || key.ends_with("_from");
            let op = self.date_operators.get(&key).and_then(Value::as_str).filter(|o| ["=", ">", ">=", "<", "<="].contains(o)).map(str::to_owned);
            let target = c.source().unwrap_or(field);
            out.push(Filter::new(Target::Column(target), Value::from(cents), &op.unwrap_or_else(|| if lower { ">=".into() } else { "<=".into() }), Kind::Number));
        }
        out
    }

    fn date_range_filters(&self) -> Vec<Filter> {
        let ranges: Map<String, Value> = self
            .usable_ranges()
            .into_iter()
            .filter(|(key, _)| !self.cfg.find(&base_field(key)).is_some_and(Col::cents))
            .collect();
        filters::date_range_filters(&ranges, &self.date_operators)
    }

    /// A data rapida: so a coluna configurada (ou `created_at`) ou uma filtravel.
    async fn quick_date_condition(&mut self) -> laravel::Result<Option<Condition>> {
        let column = self.quick_date_column.clone();
        let allowed = column == self.configured_quick_column() || self.field_is_filterable(&column);
        if self.quick_date.is_empty() || column.is_empty() || !is_plain(&column) || !allowed || self.cfg.is_hidden(&column) || self.cfg.denied.contains(&column) {
            return Ok(None);
        }
        let Some((from, to)) = filters::quick_range(&self.quick_date, laravel::time::today()) else { return Ok(None) };
        let Some(kind) = self.cfg.column_type(&column).map(str::to_owned) else { return Ok(None) };
        let expr = col(format!("{}.{column}", self.cfg.table));
        Ok(Some(expr.between(filters::temporal(&kind, from), filters::temporal(&kind, to))))
    }

    // ── Ordem e agrupamento ─────────────────────────────────────────────────

    /// `groupBy` + `groupByAggregates`: (campo, agregados validos).
    fn group_by(&self) -> Option<(String, Vec<(String, String, String)>)> {
        let field = self.cfg.key("groupBy").map(scalar_text).filter(|f| is_plain(f) && self.cfg.has_column(f))?;
        let mut aggregates = Vec::new();
        for entry in self.cfg.key("groupByAggregates").and_then(Value::as_array).into_iter().flatten() {
            let function = entry.get("aggregate").map(scalar_text).unwrap_or_default().to_uppercase();
            let column = entry.get("field").map(scalar_text).unwrap_or_default();
            if !["SUM", "COUNT", "AVG", "MIN", "MAX"].contains(&function.as_str()) {
                continue;
            }
            if if column == "*" { function != "COUNT" } else { !is_plain(&column) || !self.cfg.has_column(&column) || self.cfg.denied.contains(&column) } {
                continue;
            }
            let alias = entry.get("alias").map(scalar_text).filter(|a| !a.is_empty()).unwrap_or_else(|| if column == "*" { "count".into() } else { column.clone() });
            if !is_plain(&alias) || alias == "id" || alias == field {
                continue;
            }
            aggregates.push((function, column, alias));
        }
        Some((field, aggregates))
    }

    async fn ordered(&mut self, mut query: db::Builder) -> laravel::Result<db::Builder> {
        let table = self.cfg.table.clone();
        let direction = self.direction.clone();
        let order = |c: db::Expr| if direction == "ASC" { c.asc() } else { c.desc() };

        if let Some((field, aggregates)) = self.group_by() {
            let mut select = vec![col(format!("{table}.id")).min().alias("id"), col(format!("{table}.{field}")).alias(field.as_str())];
            for (function, column, alias) in aggregates {
                let target = if column == "*" { col("*") } else { col(format!("{table}.{column}")) };
                let expr = match function.as_str() {
                    "SUM" => target.sum(),
                    "COUNT" => target.count(),
                    "AVG" => target.avg(),
                    "MIN" => target.min(),
                    _ => target.max(),
                };
                select.push(expr.alias(alias.as_str()));
            }
            return Ok(query.select(select).group_by([format!("{table}.{field}")]).order_by(order(col(format!("{table}.{field}")))));
        }

        // A quebra vira a primeira ordem.
        if let Some(field) = self.cfg.key("groupBreak").map(scalar_text).filter(|f| is_plain(f) && self.cfg.has_column(f)) {
            query = query.order_by(col(format!("{table}.{field}")).asc());
        }

        let sort = if self.cfg.denied.contains(&self.sort) { "id".to_owned() } else { self.sort.clone() };
        let sort_col = self.cfg.find(&sort).cloned();
        let mut ordered = false;

        // Ordem por uma relacao (JOIN): um passo belongsTo, a coluna mostrada real.
        if let Some(c) = sort_col.as_ref().filter(|c| c.source().is_none()) {
            if let Some((rel, shown)) = c.relation().filter(|(r, _)| !r.contains('.')) {
                let hops = relations::resolve(&mut self.catalog, &table, &rel, self.cfg.raw.get("relations")).await?;
                if let Some(hop) = hops.as_ref().and_then(|h| h.first()).filter(|h| h.belongs_to) {
                    if is_plain(&shown) && self.catalog.has_column(&hop.table, &shown).await? {
                        let alias = if self.joined.contains(&hop.table) {
                            hop.table.clone()
                        } else {
                            let alias = "ptah_sort".to_owned();
                            query = query.left_join(
                                format!("{} as {alias}", hop.table),
                                col(format!("{table}.{}", hop.parent_key)).eq(col(format!("{alias}.{}", hop.key))),
                            );
                            if self.joins.is_empty() {
                                query = query.select([col(format!("{table}.*")).alias_star()]);
                            }
                            alias
                        };
                        query = query.order_by(order(col(format!("{alias}.{shown}"))));
                        ordered = true;
                    }
                }
            }
        }

        if !ordered {
            let column = match sort_col.as_ref() {
                Some(c) if c.source().is_some() => c.source().unwrap_or_default(),
                Some(c) => c.get("colsOrderBy").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map_or_else(|| sort.clone(), |s| s.trim().to_owned()),
                None => sort.clone(),
            };
            let mut ctx = Ctx { table: &self.cfg.table, catalog: &mut self.catalog, relations: None, joined: &self.joined };
            let target = match ctx.column(&column).await? {
                Some((qualified, _)) => col(qualified),
                None => col(format!("{table}.id")),
            };
            query = query.order_by(order(target));
        }
        // Desempate estavel entre paginas.
        if sort != "id" {
            query = query.order_by(col(format!("{table}.id")).asc());
        }
        Ok(query)
    }

    // ── A pagina ────────────────────────────────────────────────────────────

    /// Uma pagina da listagem: cada celula com o valor cru e o HTML da tela Livewire.
    pub async fn listing(&mut self) -> laravel::Result<Value> {
        // Antes da pagina: os totais leem todas as linhas, e as contam no caminho.
        let totals = self.totals().await?;
        let page = match self.page_rows().await {
            Ok(found) => found,
            Err(error) => {
                // Como o PHP: o erro vira um aviso e uma lista vazia, e as preferencias
                // (talvez a causa) sao esquecidas.
                tracing::error!(screen = %self.screen.key, search = %self.search, %error, "ptah: error loading the listing");
                let text = if self.search.is_empty() {
                    t("crud_load_error").to_owned()
                } else {
                    let term: String = self.search.chars().take(40).collect();
                    let term = if self.search.chars().count() > 40 { format!("{term}...") } else { term };
                    tr("crud_search_error", &[("term", &term)])
                };
                self.messages.push(json!({ "text": text, "level": "danger" }));
                if let Some(user) = &self.user {
                    let _ = db::table("user_preferences")
                        .filter(col("user_id").eq(crate::auth::store::db_key(user)) & col("key").eq(self.prefs_key.clone()))
                        .delete()
                        .await;
                }
                (Vec::new(), 0, 1)
            }
        };
        let (rows, total, last_page) = page;

        let visible: Vec<Col> = self.visible_columns().into_iter().cloned().collect();
        let break_col = self.cfg.key("groupBreak").map(scalar_text).and_then(|f| self.cfg.find(&f).cloned());
        let mut needs: Vec<Col> = visible.clone();
        if let Some(b) = &break_col {
            if !needs.iter().any(|c| c.field == b.field) {
                needs.push(b.clone());
            }
        }
        let shown = self.relation_values(&needs, &rows).await?;

        let actions = self.allowed_actions();
        let action_refs: Vec<&Map<String, Value>> = actions.iter().collect();
        // groupBy: o agregado de uma coluna inteira (SUM de bigint e numeric no PostgreSQL) volta
        // inteiro, como o cast `integer` do model no PHP (paridade 1.67.6).
        let grouped = self.group_by().is_some();
        let mut data = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let mut cells = Map::new();
            for c in &visible {
                let raw = row.get(&c.field).cloned().unwrap_or(Value::Null);
                let display = shown.get(&c.field).and_then(|v| v[i].clone()).unwrap_or_else(|| raw.clone());
                let raw_key = raw.clone();
                // Uma senha nunca vai ao navegador: nem o hash no `value` (o `html` ja e ••••••).
                let value = if crate::links::is(c) { Value::String(crate::links::text(&display)) } else if crate::repeater::is(c) { Value::String(crate::repeater::text(c, &raw)) } else if c.kind == "password" || matches!(raw, Value::Array(_) | Value::Object(_)) { Value::Null } else { raw };
                let value = match &value {
                    Value::String(text) if c.kind == "richtext" => Value::String(crate::rich_text::text(text)),
                    Value::String(text) if grouped && matches!(c.data_type.as_str(), "smallint" | "integer" | "bigint") => {
                        #[allow(clippy::cast_possible_truncation)]
                        text.trim().parse::<f64>().ok().map_or(value.clone(), |n| json!(n.trunc() as i64))
                    }
                    _ => value,
                };
                cells.insert(c.field.clone(), json!({ "value": value, "html": self.listing_cell(c, &raw_key, &display, row) }));
            }
            data.push(json!({
                "id": row.get("id").cloned().unwrap_or(Value::Null),
                "cells": cells,
                "style": render::row_style(&self.cfg, row),
                "actions": render::row_actions(&action_refs, row),
                "link": render::row_link(&self.cfg, row),
                "trashed": row.get("deleted_at").is_some_and(|v| !v.is_null()),
            }));
        }

        let breaks = self.breaks(&rows, break_col.as_ref(), shown.get(break_col.as_ref().map_or("", |c| c.field.as_str())));

        let counts = self.tab_counts().await?;
        let mut answer = json!({
            "data": data,
            "meta": {
                "page": self.page, "per_page": self.safe_per_page(), "total": total, "last_page": last_page,
                "sort": self.sort, "direction": self.direction, "search": self.search, "trashed": self.trashed,
            },
            "state": self.state(),
            "totals": totals,
            "breaks": breaks,
            "messages": self.messages,
        });
        if let Some(counts) = counts {
            answer["tabCounts"] = counts;
        }
        Ok(answer)
    }

    pub(crate) async fn page_rows(&mut self) -> laravel::Result<(Vec<Map<String, Value>>, u64, u64)> {
        let base = self.base_query().await?;
        let query = self.ordered(base).await?;
        // Contado ja com o agrupamento (`groupBy`: um por grupo, como o paginate do PHP).
        let total = match self.counted {
            Some(n) => n,
            None => query.count().await?,
        };
        let per_page = self.safe_per_page();
        let last_page = total.div_ceil(per_page).max(1);
        // Uma pagina depois da ultima mostra a ultima, nao uma lista vazia.
        if self.page > last_page {
            self.page = last_page;
        }
        if total == 0 {
            return Ok((Vec::new(), 0, last_page));
        }
        let rows = query.for_page(self.page, per_page).get::<JsonRow>().await?;
        Ok((rows.into_iter().map(|JsonRow(r)| self.visible_row(r)).collect(), total, last_page))
    }

    /// A linha sem os atributos das colunas negadas nem os escondidos (`Screen::hidden`): nem
    /// celula, nem placeholder, nem estilo os ve.
    pub(crate) fn visible_row(&self, mut row: Map<String, Value>) -> Map<String, Value> {
        crate::permission::strip_denied(&mut row, &self.cfg.denied);
        crate::permission::strip_denied(&mut row, &self.cfg.hidden);
        row
    }

    /// O valor mostrado de cada coluna de relacao (`colsRelacao` + `colsRelacaoExibe`,
    /// `colsRelacaoNested`), por linha: uma consulta por passo para a pagina.
    async fn relation_values(&mut self, cols: &[Col], rows: &[Map<String, Value>]) -> laravel::Result<std::collections::HashMap<String, Vec<Option<Value>>>> {
        let mut out = std::collections::HashMap::new();
        if rows.is_empty() {
            return Ok(out);
        }
        let table = self.cfg.table.clone();
        for c in cols {
            if crate::links::is(c) {
                out.insert(c.field.clone(), crate::links::read(&mut self.catalog, c, rows).await?.into_iter().map(Some).collect());
                continue;
            }
            let nested = c.text("colsRelacaoNested");
            let (path, column) = if !nested.is_empty() {
                match nested.rsplit_once('.') {
                    Some((p, col)) => (p.to_owned(), col.to_owned()),
                    None => continue,
                }
            } else if let Some((rel, shown)) = c.relation() {
                (rel, shown)
            } else {
                continue;
            };
            let Some(hops) = relations::resolve(&mut self.catalog, &table, &path, self.cfg.raw.get("relations")).await? else { continue };
            let last = hops.last().map(|h| h.table.clone()).unwrap_or_default();
            if !is_plain(&column) || !self.catalog.has_column(&last, &column).await? {
                continue;
            }
            out.insert(c.field.clone(), relations::load_values(&hops, &column, rows).await?);
        }
        Ok(out)
    }

    /// As acoes de linha que esta pessoa ve (`actionPermission`).
    fn allowed_actions(&self) -> Vec<Map<String, Value>> {
        self.cfg
            .actions
            .iter()
            .filter(|a| self.ability(&a.get("actionPermission").map(scalar_text).unwrap_or_default()))
            .cloned()
            .collect()
    }

    // ── Totais e quebras ────────────────────────────────────────────────────

    /// Os pares (campo, agregado) de `totalizadores`, sem repetir.
    pub(crate) fn totals_config(&self) -> Vec<(String, String)> {
        let Some(tot) = self.cfg.key("totalizadores") else { return Vec::new() };
        if !tot.get("enabled").is_some_and(render::php_truthy) {
            return Vec::new();
        }
        let mut out: Vec<(String, String)> = Vec::new();
        for entry in tot.get("columns").and_then(Value::as_array).into_iter().flatten() {
            let field = entry.get("field").map(scalar_text).unwrap_or_default();
            let aggregate = entry.get("aggregate").map_or_else(|| "sum".to_owned(), scalar_text);
            if field.is_empty() || !is_safe(&field) || out.iter().any(|(f, a)| *f == field && *a == aggregate) {
                continue;
            }
            out.push((field, aggregate));
        }
        out
    }

    /// `totalizadoresItems` com o `text` do rodape: a mesma consulta filtrada da listagem.
    pub(crate) async fn totals(&mut self) -> laravel::Result<Vec<Value>> {
        let items = self.totals_config();
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let mut select = Vec::new();
        let mut known = Vec::new();
        for (i, (field, aggregate)) in items.iter().enumerate() {
            let mut ctx = Ctx { table: &self.cfg.table, catalog: &mut self.catalog, relations: None, joined: &self.joined };
            let Some((qualified, _)) = ctx.column(field).await? else { continue };
            let target = col(qualified);
            let expr = match aggregate.as_str() {
                "sum" => target.sum(),
                "count" => target.count(),
                "avg" => target.avg(),
                "max" => target.max(),
                "min" => target.min(),
                _ => continue,
            };
            select.push(expr.alias(format!("t{i}").as_str()));
            known.push(i);
        }
        let found = if select.is_empty() {
            Map::new()
        } else {
            let base = self.base_query().await?;
            // Uma linha da listagem so e uma linha da consulta sem agrupamento nem distinct.
            let counts = self.group_by().is_none() && !(self.distinct && !self.joins.is_empty());
            if counts {
                select.push(col("*").count().alias("ptah_n"));
            }
            let mut row = base.unordered().select(select).first::<JsonRow>().await.ok().flatten().map(|JsonRow(r)| r).unwrap_or_default();
            if counts {
                self.counted = row.get("ptah_n").and_then(Value::as_u64);
            }
            std::mem::take(&mut row)
        };
        let mut out = Vec::new();
        for (i, (field, aggregate)) in items.iter().enumerate() {
            if !known.contains(&i) {
                // Um campo que nao e coluna: o PHP derrubaria a consulta; aqui o total sai nulo.
                continue;
            }
            let raw = found.get(&format!("t{i}")).cloned().unwrap_or(Value::Null);
            let value = match aggregate.as_str() {
                "sum" if raw.is_null() => Value::from(0),
                "count" => Value::from(php::float_of(&raw) as i64),
                "avg" => Value::from((php::float_of(&raw) * 100.0).round() / 100.0),
                _ => raw,
            };
            let col = self.cfg.find(field);
            let text = if value.is_null() { Value::Null } else { Value::String(render::total_text(col, &value, aggregate != "count", false)) };
            out.push(json!({ "field": field, "aggregate": aggregate, "value": value, "text": text }));
        }
        Ok(out)
    }

    /// `groupBreaks`: o cabecalho antes da primeira linha de cada grupo e o subtotal das
    /// colunas totalizadas sobre as linhas do grupo nesta pagina.
    fn breaks(&self, rows: &[Map<String, Value>], break_col: Option<&Col>, shown: Option<&Vec<Option<Value>>>) -> Vec<Value> {
        let Some(field) = self.cfg.key("groupBreak").map(scalar_text).filter(|f| !f.is_empty()) else { return Vec::new() };
        if rows.is_empty() {
            return Vec::new();
        }
        let period = self.cfg.key("groupBreakPeriod").map(scalar_text).filter(|p| ["day", "month", "year"].contains(&p.as_str()));
        let label = break_col.map_or_else(|| field.clone(), |c| c.label.clone());
        let totalled = break_totals(&self.totals_config());
        let lang = lang::current();
        let mut groups: Vec<(usize, usize, String, Vec<(String, Aggregate)>)> = Vec::new();
        let mut previous: Option<String> = None;
        for (index, row) in rows.iter().enumerate() {
            let raw = row.get(&field).cloned().unwrap_or(Value::Null);
            let mut current = render::php_string(&raw);
            let mut title = None;
            if let Some(period) = &period {
                if !current.is_empty() {
                    if let Some(dt) = php::parse_datetime(&current) {
                        current = php::date_format(dt, match period.as_str() { "day" => "Y-m-d", "month" => "Y-m", _ => "Y" }, lang);
                        title = Some(match period.as_str() {
                            "day" => match lang {
                                lang::Lang::PtBr => php::date_format(dt, "d/m/Y", lang),
                                lang::Lang::En => php::date_format(dt, "m/d/Y", lang),
                            },
                            "month" => format!("{} {}", php::month_name(dt.month(), lang), dt.year()),
                            _ => dt.year().to_string(),
                        });
                    }
                }
            }
            if previous.as_ref() != Some(&current) || groups.is_empty() {
                let heading = match (title, break_col) {
                    (Some(t), _) => render::escape(&php::ucfirst(&t)),
                    (None, Some(c)) => {
                        let display = shown.and_then(|s| s[index].clone()).unwrap_or_else(|| raw.clone());
                        render::cell(c, &display, row)
                    }
                    (None, None) => render::escape(&current),
                };
                groups.push((index, 0, heading, totalled.clone()));
            }
            previous = Some(current);
            let group = groups.last_mut().expect("um grupo");
            group.1 += 1;
            for (total, aggregate) in &mut group.3 {
                aggregate.push(row.get(total.as_str()).unwrap_or(&Value::Null));
            }
        }
        groups
            .into_iter()
            .map(|(start, count, title, aggregates)| {
                // Cada subtotal com o agregado do proprio totalizador (antes: sempre a soma —
                // com `count(id)` o subtotal mostrava a soma dos ids), formatado como o total.
                let subtotals: Map<String, Value> = aggregates
                    .into_iter()
                    .filter_map(|(f, aggregate)| {
                        let value = aggregate.value();
                        (!value.is_null()).then(|| {
                            let text = render::total_text(self.cfg.find(&f), &value, aggregate.kind != aggregate::Kind::Count, true);
                            (f, Value::String(text))
                        })
                    })
                    .collect();
                json!({ "start": start, "count": count, "label": label, "title": title, "subtotals": subtotals })
            })
            .collect()
    }

    // ── Schema e preferencias ───────────────────────────────────────────────

    pub fn preferences(&self) -> Value {
        let known = self.known_fields();
        let columns: Map<String, Value> = self
            .columns
            .iter()
            .filter(|(f, _)| known.contains(f))
            .map(|(f, v)| (f.clone(), Value::Bool(render::php_truthy(v))))
            .collect();
        let order: Vec<&String> = self.column_order.iter().filter(|f| known.contains(f)).collect();
        let widths: Map<String, Value> = self.column_widths.iter().filter(|(f, _)| known.contains(f)).map(|(f, v)| (f.clone(), v.clone())).collect();
        let mut out = json!({
            "columns": columns,
            "column_order": order,
            "column_widths": widths,
            "view_mode": self.view_mode,
            "view_density": self.view_density,
            "actions_collapsed": self.actions_collapsed,
            "saved_filters": self.saved_filters,
            "search_history": self.search_history,
        });
        if !self.charts.is_empty() {
            out["charts_hidden"] = json!(self.charts_hidden);
        }
        out
    }

    /// Muda so as chaves enviadas, cada uma pela regra do setter do Livewire.
    pub async fn update_preferences(&mut self, input: &Value) -> laravel::Result<()> {
        self.remember = true;
        if let Some(map) = input.get("columns").and_then(Value::as_object) {
            for (field, visible) in map {
                if self.columns.contains_key(field) {
                    self.columns.insert(field.clone(), Value::Bool(config::truthy_filter(Some(visible))));
                }
            }
        }
        if let Some(list) = input.get("column_order").and_then(Value::as_array) {
            self.column_order = list.iter().filter_map(Value::as_str).filter(|f| self.columns.contains_key(*f)).map(str::to_owned).collect();
        }
        if let Some(map) = input.get("column_widths").and_then(Value::as_object) {
            for (field, width) in map {
                if self.columns.contains_key(field) && php::value_is_numeric(width) {
                    self.column_widths.insert(field.clone(), Value::from((php::float_of(width) as i64).max(60)));
                }
            }
        }
        if let Some(density) = input.get("view_density").and_then(Value::as_str) {
            if ["global", "compact", "comfortable", "spacious"].contains(&density) {
                self.view_density = density.to_owned();
            }
        }
        if let Some(mode) = input.get("view_mode").and_then(Value::as_str) {
            // `setViewMode`: kanban e calendario so onde a tela os tem.
            let board = (mode == "kanban" && crate::boards::kanban_enabled(&self.cfg)) || (mode == "calendar" && crate::boards::calendar_enabled(&self.cfg));
            if ["auto", "table", "cards"].contains(&mode) || board {
                self.view_mode = mode.to_owned();
            }
        }
        if let Some(Value::Bool(collapsed)) = input.get("actions_collapsed") {
            self.actions_collapsed = *collapsed;
        }
        if let Some(Value::Bool(hidden)) = input.get("charts_hidden") {
            self.charts_hidden = *hidden;
        }
        if input.get("clear_search_history") == Some(&Value::Bool(true)) {
            self.search_history.clear();
        }
        self.save_preferences().await
    }

    /// Guarda um conjunto de filtros com um nome (ate 80 caracteres).
    pub async fn save_filter(&mut self, name: &str, filters: &Map<String, Value>) -> laravel::Result<()> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Ok(());
        }
        self.remember = true;
        self.saved_filters.insert(name.to_owned(), Value::Object(php_array_filter(filters)));
        self.save_preferences().await
    }

    pub async fn forget_filter(&mut self, name: &str) -> laravel::Result<()> {
        self.remember = true;
        self.saved_filters.remove(name);
        self.save_preferences().await
    }

    /// As colunas que a pessoa pode mostrar ou esconder, na ordem dela (ExtrasApiController).
    pub fn column_list(&self) -> Vec<Value> {
        let prefs = self.preferences();
        let visible = prefs["columns"].as_object().cloned().unwrap_or_default();
        let mut labels: Vec<(String, String)> = Vec::new();
        for c in &self.cfg.cols {
            if visible.contains_key(&c.field) && c.field != "id" && !labels.iter().any(|(f, _)| *f == c.field) {
                labels.push((c.field.clone(), c.label.clone()));
            }
        }
        let mut order: Vec<String> = prefs["column_order"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|f| labels.iter().any(|(l, _)| l == f)).map(str::to_owned).collect();
        for (f, _) in &labels {
            if !order.contains(f) {
                order.push(f.clone());
            }
        }
        order
            .into_iter()
            .map(|f| {
                let label = labels.iter().find(|(l, _)| *l == f).map(|(_, l)| l.clone()).unwrap_or_default();
                json!({ "field": f, "label": label, "visible": visible.get(&f).is_some_and(render::php_truthy) })
            })
            .collect()
    }

    /// Volta ao padrao da tela (todas visiveis, sem ordem nem larguras); com `field`, so a largura dela.
    pub async fn reset_columns(&mut self, field: Option<&str>) -> laravel::Result<()> {
        self.remember = true;
        match field {
            Some(f) => {
                self.column_widths.remove(f);
            }
            None => {
                self.column_order.clear();
                self.column_widths.clear();
                for v in self.columns.values_mut() {
                    *v = Value::Bool(true);
                }
            }
        }
        self.save_preferences().await
    }

    /// As acoes em massa que esta pessoa pode rodar na vista atual (nunca na lixeira).
    pub fn bulk_actions(&self) -> Vec<Map<String, Value>> {
        if self.trashed {
            return Vec::new();
        }
        self.cfg
            .key("bulkActions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .filter(|ba| !ba.get("action").map(scalar_text).unwrap_or_default().is_empty())
            .filter(|ba| {
                let permission = ba.get("permission").map(scalar_text).unwrap_or_default();
                if permission.trim().is_empty() { self.perms.update } else { self.ability(&permission) }
            })
            .cloned()
            .collect()
    }

    /// `features()`: o que mais a tela tem ligado para esta pessoa (cada endpoint confere de novo).
    pub async fn features(&self) -> Value {
        let settings = crate::settings::current();
        let attachments = self.attachments_enabled().await;
        let mut features = json!({
            "history": self.history_enabled().await,
            "attachments": attachments,
            "attachmentsWrite": attachments && self.perms.update,
            "import": self.import_enabled(),
            "kanban": crate::boards::kanban_enabled(&self.cfg),
            "calendar": crate::boards::calendar_enabled(&self.cfg),
            "formDraft": crate::draft::enabled(&self.cfg),
            "masterDetail": crate::details::enabled(&self.cfg),
            "quickDates": true, "advancedSearch": true,
            "responsiveCards": settings.responsive_cards,
            "copyCell": self.cfg.key("uiPreferences").and_then(|u| u.get("copyCell")).is_none_or(render::php_truthy),
            "undoDelete": self.cfg.soft_deletes(),
            "filterModal": settings.filter_panel == "modal",
            "rowActionsMerged": settings.row_actions != "columns",
        });
        if self.compare_enabled() {
            features["compare"] = json!(true);
        }
        features
    }

    pub async fn schema(&self) -> Value {
        let columns: Vec<Value> = self
            .visible_columns()
            .into_iter()
            .map(|c| json!({ "field": c.field, "label": c.label, "type": c.kind, "renderer": c.renderer, "align": c.align, "sortBy": self.sort_by(c) }))
            .collect();
        let filters: Vec<Value> = self
            .cfg
            .cols
            .iter()
            .filter(|c| c.filterable && !self.cfg.is_hidden(&c.field))
            .map(|c| json!({ "field": c.field, "label": c.label, "type": c.kind, "options": options(c) }))
            .collect();
        let bulk: Vec<Value> = self
            .bulk_actions()
            .iter()
            .map(|ba| {
                json!({
                    "action": ba.get("action").map(scalar_text).unwrap_or_default(),
                    "label": ba.get("label").map(scalar_text).filter(|s| !s.is_empty()).unwrap_or_else(|| ba.get("action").map(scalar_text).unwrap_or_default()),
                    "icon": ba.get("icon").map(scalar_text).map(|i| render::icon_class(&i)),
                    "confirm": ba.get("confirm").cloned().unwrap_or(Value::Null),
                })
            })
            .collect();
        let soft = self.cfg.soft_deletes();
        let mut schema = json!({
            "title": self.cfg.title,
            "titleSingular": self.cfg.title_singular,
            "key": "id",
            "columns": columns,
            "form": crate::form::fields(&self.cfg),
            "filters": filters,
            "permissions": {
                "canRead": self.perms.read, "canCreate": self.perms.create, "canUpdate": self.perms.update,
                "canDelete": self.perms.delete, "canRestore": self.perms.restore,
                "canExport": self.perms.export,
            },
            "bulkActions": bulk,
            "selectable": self.perms.delete || !bulk.is_empty() || self.compare_enabled(),
            "export": { "enabled": self.export_on(), "formats": crate::export::formats(&self.cfg) },
            "trash": self.cfg.allows("restore") && soft,
            "defaults": { "sort": self.sort, "direction": self.direction, "per_page": self.safe_per_page() },
            "preferences": self.preferences(),
            "features": self.features().await,
            // O ouvinte do websocket da tela (`broadcast` na config): o mesmo canal e evento do PHP.
            "broadcast": crate::realtime::describe(&self.cfg, self.company),
        });
        if !self.tabs.is_empty() {
            schema["tabs"] = self.tabs.iter().map(ListingTab::schema).collect();
        }
        if !self.charts.is_empty() {
            schema["charts"] = self.charts.iter().map(ListingChart::schema).collect();
        }
        schema
    }

    // ── Comparar registros ──────────────────────────────────────────────────

    /// `compare.enabled` da tela, ou `PTAH_CRUD_COMPARE`. Com `groupBy` uma linha nao e um registro.
    pub fn compare_enabled(&self) -> bool {
        use crate::crud_store::php_empty;
        php_empty(self.cfg.key("groupBy"))
            && match self.cfg.key("compare").and_then(|c| c.get("enabled")).filter(|v| !v.is_null()) {
                Some(enabled) => !php_empty(Some(enabled)),
                None => crate::settings::current().compare,
            }
    }

    /// Todas as colunas que a pessoa pode ler, tambem as que ela tirou da listagem.
    fn readable_columns(&mut self) -> Vec<Col> {
        let chosen = std::mem::take(&mut self.columns);
        let cols: Vec<Col> = self.visible_columns().into_iter().filter(|c| c.kind != "password").cloned().collect();
        self.columns = chosen;
        cols
    }

    /// Uma linha por campo, uma celula por registro, na ordem dos ids. Os ids vem do cliente: sao
    /// lidos pela consulta da listagem. None: nao sao de 2 a 10 registros dela.
    pub async fn comparison(&mut self, given: &[Value]) -> laravel::Result<Option<Value>> {
        let mut ids: Vec<String> = Vec::new();
        for id in given.iter().filter(|v| matches!(v, Value::String(_) | Value::Number(_))).map(scalar_text) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        if !(COMPARE_MIN..=COMPARE_MAX).contains(&ids.len()) {
            return Ok(None);
        }
        let kind = self.cfg.column_type("id").unwrap_or("bigint").to_owned();
        let keys: Vec<db::Value<'static>> = ids.iter().filter_map(|id| filters::bind(&kind, id)).collect();
        let key = format!("{}.id", self.cfg.table);
        let found = self.base_query().await?.filter(col(key).is_in(keys)).get::<JsonRow>().await?;
        let found: Vec<Map<String, Value>> = found.into_iter().map(|JsonRow(r)| self.visible_row(r)).collect();
        let rows: Vec<Map<String, Value>> =
            ids.iter().filter_map(|id| found.iter().find(|r| r.get("id").map(scalar_text).as_ref() == Some(id)).cloned()).collect();
        if rows.len() < COMPARE_MIN {
            return Ok(None);
        }

        let cols = self.readable_columns();
        let shown = self.relation_values(&cols, &rows).await?;
        let mut fields = Vec::new();
        for c in &cols {
            // Lado a lado, o texto formatado vai inteiro.
            let mut whole = c.clone();
            whole.raw.insert("_wholeText".into(), Value::Bool(true));
            let c = &whole;
            let mut cells = Vec::new();
            for (i, row) in rows.iter().enumerate() {
                let raw = row.get(&c.field).cloned().unwrap_or(Value::Null);
                let display = shown.get(&c.field).and_then(|v| v[i].clone()).unwrap_or_else(|| raw.clone());
                cells.push(self.listing_cell(c, &raw, &display, row));
            }
            let same = cells.iter().all(|cell| *cell == cells[0]);
            fields.push(json!({ "field": c.field, "label": c.label, "same": same, "cells": cells }));
        }
        let records: Vec<Value> = rows.iter().map(|r| json!({ "id": r.get("id") })).collect();
        Ok(Some(json!({ "records": records, "fields": fields })))
    }

    /// O que a tela responde a busca da barra do topo: a busca dela, na consulta dela, em texto
    /// (id, titulo, detalhe). Os mais novos primeiro.
    pub(crate) async fn search_hits(&mut self, term: &str, limit: u64) -> laravel::Result<Vec<(Value, String, String)>> {
        self.search = term.to_owned();
        let key = format!("{}.id", self.cfg.table);
        let found = self.base_query().await?.order_by(col(key).desc()).limit(limit).get::<JsonRow>().await?;
        let rows: Vec<Map<String, Value>> = found.into_iter().map(|JsonRow(r)| self.visible_row(r)).collect();
        let cols: Vec<Col> = self
            .readable_columns()
            .into_iter()
            .filter(|c| c.field != "id" && !matches!(c.kind.as_str(), "boolean" | "image" | "file") && !matches!(c.renderer.as_deref(), Some("boolean" | "image")))
            .collect();
        let shown = self.relation_values(&cols, &rows).await?;
        let mut hits = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let id = row.get("id").cloned().unwrap_or(Value::Null);
            let mut texts: Vec<String> = cols
                .iter()
                .map(|c| {
                    let raw = row.get(&c.field).cloned().unwrap_or(Value::Null);
                    let display = shown.get(&c.field).and_then(|v| v[i].clone()).unwrap_or(raw);
                    crate::global_search::cell_text(&render::cell(c, &display, row))
                })
                .filter(|text| !matches!(text.as_str(), "" | "—" | "-"))
                .take(3)
                .collect();
            let title = if texts.is_empty() { format!("#{}", scalar_text(&id)) } else { texts.remove(0) };
            hits.push((id, title, texts.join(" · ")));
        }
        Ok(hits)
    }

    // ── Acoes em massa ──────────────────────────────────────────────────────

    /// `selectAllMatching`: os ids de toda a listagem (busca, filtros), ate o teto.
    pub async fn matching_ids(&mut self) -> laravel::Result<Vec<Value>> {
        let table = self.cfg.table.clone();
        let rows = self
            .base_query()
            .await?
            .select([col(format!("{table}.id")).alias("id")])
            .order_by(col(format!("{table}.id")).asc())
            .limit(SELECT_ALL_MATCHING_CAP)
            .get::<JsonRow>()
            .await?;
        Ok(rows.into_iter().filter_map(|JsonRow(mut r)| r.remove("id")).collect())
    }

    /// `delete`, `restore`, `force-delete` ou uma acao configurada, sobre os ids. `remaining`:
    /// os que o motor nao processou.
    pub async fn bulk(&mut self, action: &str, ids: &[Value], request: &Request) -> laravel::Result<(bool, Vec<String>)> {
        let mut selected: Vec<String> = ids.iter().filter(|v| matches!(v, Value::String(_) | Value::Number(_))).map(scalar_text).collect();
        if !selected.is_empty() {
            let table = self.cfg.table.clone();
            let kind = self.cfg.column_type("id").unwrap_or("bigint").to_owned();
            let keys: Vec<db::Value<'static>> = selected.iter().filter_map(|id| filters::bind(&kind, id)).collect();
            let soft = self.cfg.soft_deletes();
            // Os ids que o cliente mandou, so dentro da empresa ativa.
            let scope = self.scope.clone();
            let locked = crate::details::locked_condition(&self.screen, &self.cfg, true);
            let in_scope = |c: Condition| {
                let c = match &locked {
                    Some(lock) => c & lock.clone(),
                    None => c,
                };
                match &scope {
                    Some((field, company)) => c & col(format!("{table}.{field}")).eq(*company),
                    None => c,
                }
            };
            let by_id = in_scope(col(format!("{table}.id")).is_in(keys.clone()));
            match action {
                "delete" | "force-delete" if self.perms.delete => {
                    let force = action == "force-delete";
                    // GuardsDeletion / beforeDelete: as linhas barradas ficam (`remaining`).
                    let blocked = self.blocked_rows(&keys, request).await?;
                    let keys: Vec<db::Value<'static>> = selected.iter().filter(|id| !blocked.iter().any(|(b, _)| b == *id)).filter_map(|id| filters::bind(&kind, id)).collect();
                    let by_id = in_scope(col(format!("{table}.id")).is_in(keys.clone()));
                    // As regras de notificacao (`deleted`, uma por linha, como o `each->delete()` do
                    // PHP): as linhas lidas antes de sair, so quando a tela tem regra para isso.
                    let rules = crate::notification::crud::Rules::load(&table).await.filter(|r| r.wants("deleted"));
                    let doomed = match &rules {
                        Some(_) => {
                            let mut rows = db::table(table.as_str()).filter(in_scope(col(format!("{table}.id")).is_in(keys.clone())));
                            if soft {
                                rows = rows.filter(if force { col("deleted_at").is_not_null() } else { col("deleted_at").is_null() });
                            }
                            rows.get::<JsonRow>().await.unwrap_or_default()
                        }
                        None => Vec::new(),
                    };
                    // O historico (`deleted` por linha, como o `each->delete()` do PHP): os ids que saem.
                    let leaving: Vec<Value> = if crate::history::recorded(&table).await {
                        let mut rows = db::table(table.as_str()).select([col(format!("{table}.id")).alias("id")]).filter(in_scope(col(format!("{table}.id")).is_in(keys.clone())));
                        if soft {
                            rows = rows.filter(if force { col("deleted_at").is_not_null() } else { col("deleted_at").is_null() });
                        }
                        rows.get::<JsonRow>().await.unwrap_or_default().into_iter().filter_map(|JsonRow(mut r)| r.remove("id")).collect()
                    } else {
                        Vec::new()
                    };
                    // Definitiva so do que ja esta na lixeira (1.41.10).
                    let going = || {
                        let query = db::table(table.as_str()).filter(by_id.clone());
                        match (soft, force) {
                            (true, true) => query.filter(col("deleted_at").is_not_null()),
                            (true, false) => query.filter(col("deleted_at").is_null()),
                            _ => query,
                        }
                    };
                    let done = crate::plugin::together(async || {
                        let rows = if crate::plugin::listening() { going().get::<JsonRow>().await? } else { Vec::new() };
                        let done = if soft && !force { going().update(Values::new().set("deleted_at", crate::dialect::now())).await? } else { going().delete().await? };
                        for JsonRow(row) in &rows {
                            crate::plugin::announce(&self.screen.key, &table, request, if soft && force { "force_deleted" } else { "deleted" }, row.get("id").unwrap_or(&Value::Null), Some(row), None, Map::new()).await?;
                        }
                        Ok(done)
                    })
                    .await?;
                    selected.retain(|id| blocked.iter().any(|(b, _)| b == id));
                    for id in &leaving {
                        crate::history::event(&table, id, "deleted", Some(request)).await;
                    }
                    if let Some(rules) = &rules {
                        for JsonRow(row) in &doomed {
                            rules.fire("deleted", row, request).await;
                        }
                    }
                    if done > 0 {
                        let n = done.to_string();
                        let (key, level) = if force { ("bulk_toast_force_deleted", "danger") } else { ("bulk_toast_deleted", "warn") };
                        self.messages.push(json!({ "text": tr(key, &[("n", &n)]), "level": level }));
                    }
                    if let Some((_, reason)) = blocked.first() {
                        self.messages.push(json!({ "text": reason, "level": "danger" }));
                    }
                }
                "restore" if self.perms.restore && self.cfg.allows("restore") => {
                    if soft {
                        let rules = crate::notification::crud::Rules::load(&table).await.filter(|r| r.wants("updated"));
                        let restoring: Vec<Value> = match &rules {
                            Some(_) => db::table(table.as_str())
                                .select([col(format!("{table}.id")).alias("id")])
                                .filter(in_scope(col(format!("{table}.id")).is_in(keys.clone())) & col("deleted_at").is_not_null())
                                .get::<JsonRow>()
                                .await
                                .unwrap_or_default()
                                .into_iter()
                                .filter_map(|JsonRow(mut r)| r.remove("id"))
                                .collect(),
                            None => Vec::new(),
                        };
                        let coming_back: Vec<Value> = if crate::history::recorded(&table).await {
                            db::table(table.as_str())
                                .select([col(format!("{table}.id")).alias("id")])
                                .filter(in_scope(col(format!("{table}.id")).is_in(keys.clone())) & col("deleted_at").is_not_null())
                                .get::<JsonRow>()
                                .await
                                .unwrap_or_default()
                                .into_iter()
                                .filter_map(|JsonRow(mut r)| r.remove("id"))
                                .collect()
                        } else {
                            Vec::new()
                        };
                        let back = || db::table(table.as_str()).filter(by_id.clone() & col("deleted_at").is_not_null());
                        crate::plugin::together(async || {
                            let rows = if crate::plugin::listening() { back().get::<JsonRow>().await? } else { Vec::new() };
                            back().update(Values::new().set("deleted_at", db::Value::Timestamp(None))).await?;
                            for JsonRow(mut row) in rows {
                                row.insert("deleted_at".into(), Value::Null);
                                let id = row.get("id").cloned().unwrap_or(Value::Null);
                                crate::plugin::announce(&self.screen.key, &table, request, "restored", &id, None, Some(&row), Map::new()).await?;
                            }
                            Ok(())
                        })
                        .await?;
                        for id in &coming_back {
                            crate::history::event(&table, id, "restored", Some(request)).await;
                        }
                        // Restaurar e um `save()` no Eloquent: o `updated` de cada linha.
                        if let Some(rules) = &rules {
                            let ids: Vec<db::Value<'static>> = restoring.iter().filter_map(|id| filters::bind(&kind, &scalar_text(id))).collect();
                            if !ids.is_empty() {
                                for JsonRow(row) in db::table(table.as_str()).filter(col("id").is_in(ids)).get::<JsonRow>().await.unwrap_or_default() {
                                    rules.fire("updated", &row, request).await;
                                }
                            }
                        }
                    }
                    let n = selected.len().to_string();
                    selected.clear();
                    self.messages.push(json!({ "text": tr("bulk_toast_restored", &[("n", &n)]), "level": "success" }));
                }
                "delete" | "force-delete" | "restore" => {}
                custom => {
                    if let Some(config) = self.bulk_actions().into_iter().find(|ba| ba.get("action").map(scalar_text).as_deref() == Some(custom)) {
                        // Os ids que o cliente escolheu, re-escopados pela tela.
                        let mut scoped = db::table(table.as_str()).select([col(format!("{table}.id")).alias("id")]).filter(by_id);
                        if soft {
                            scoped = scoped.filter(col(format!("{table}.deleted_at")).is_null());
                        }
                        let scoped: Vec<Value> = scoped.get::<JsonRow>().await?.into_iter().filter_map(|JsonRow(mut r)| r.remove("id")).collect();
                        if !scoped.is_empty() {
                            let method = config.get("method").map(scalar_text).unwrap_or_default();
                            if let Some((class, key)) = method.split_once('@') {
                                match bulk::find(class) {
                                    Some(handler) => {
                                        if let Err(error) = handler.handle(&scoped, &self.screen.key, key).await {
                                            tracing::error!(action = custom, %error, "ptah: the bulk action failed");
                                        }
                                    }
                                    None => tracing::warn!(action = custom, class, "ptah: bulk action without a registered BulkActionHandler — not called"),
                                }
                            }
                            selected.clear();
                        }
                    }
                }
            }
        }
        Ok((!ids.is_empty() && selected.is_empty(), selected))
    }

    // ── Exportacao (HasCrudExport) ──────────────────────────────────────────

    /// As colunas que saem no arquivo: as visiveis, sem acao nem senha (o hash, 1.48.0).
    pub(crate) fn export_columns(&self) -> Vec<Col> {
        self.visible_columns().into_iter().filter(|c| !matches!(c.kind.as_str(), "action" | "password")).cloned().collect()
    }

    /// Quantas linhas a listagem filtrada tem (o `getCountForPagination` do `asyncThreshold`).
    pub(crate) async fn listing_count(&mut self) -> laravel::Result<u64> {
        let base = self.base_query().await?;
        let query = self.ordered(base).await?;
        Ok(query.count().await?)
    }

    /// As colunas que um arquivo ja pedido ainda pode levar (a re-autorizacao do download e do
    /// job, o `filterExportColumns` do PHP): as da config que nao sao acao, senha, atributo
    /// escondido nem negadas — nao a visibilidade de agora (a pessoa pode ter escondido uma
    /// coluna depois de pedir).
    pub(crate) fn exportable_columns(&self) -> Vec<Col> {
        self.cfg
            .cols
            .iter()
            .filter(|c| !self.cfg.is_hidden(&c.field) && !self.cfg.denied.contains(&c.field))
            .filter(|c| !matches!(c.kind.as_str(), "action" | "password"))
            .cloned()
            .collect()
    }

    /// Os ids da listagem filtrada, na ordem dela, ate `max` (e se havia mais).
    pub(crate) async fn listing_ids(&mut self, max: u64) -> laravel::Result<(Vec<Value>, bool)> {
        let base = self.base_query().await?;
        let query = self.ordered(base).await?;
        let rows = query.limit(max + 1).get::<JsonRow>().await?;
        let mut ids: Vec<Value> = rows.into_iter().filter_map(|JsonRow(mut r)| r.remove("id")).collect();
        let truncated = ids.len() as u64 > max;
        ids.truncate(max as usize);
        Ok((ids, truncated))
    }

    /// Os ids escolhidos (`selectedRows`), re-escopados pela listagem: um id de fora da
    /// busca/filtros/lixeira nao entra (bulkExport do PHP). Na ordem da listagem, ate `max`.
    pub(crate) async fn scoped_ids(&mut self, ids: &[Value], max: u64) -> laravel::Result<Vec<Value>> {
        let kind = self.cfg.column_type("id").unwrap_or("bigint").to_owned();
        let keys: Vec<db::Value<'static>> = ids.iter().filter(|v| matches!(v, Value::String(_) | Value::Number(_))).filter_map(|v| filters::bind(&kind, &scalar_text(v))).collect();
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let table = self.cfg.table.clone();
        let base = self.base_query().await?.filter(col(format!("{table}.id")).is_in(keys));
        let query = self.ordered(base).await?;
        let rows = query.limit(max.max(1)).get::<JsonRow>().await?;
        Ok(rows.into_iter().filter_map(|JsonRow(mut r)| r.remove("id")).collect())
    }

    /// As linhas de `ids` (na ordem dos ids), com o valor MOSTRADO de cada coluna de
    /// relacao no lugar do id (o que a celula da listagem mostra).
    pub(crate) async fn export_rows(&mut self, ids: &[Value], cols: &[Col]) -> laravel::Result<Vec<Map<String, Value>>> {
        let kind = self.cfg.column_type("id").unwrap_or("bigint").to_owned();
        let keys: Vec<db::Value<'static>> = ids.iter().filter_map(|v| filters::bind(&kind, &scalar_text(v))).collect();
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let table = self.cfg.table.clone();
        let found = self.base_query().await?.filter(col(format!("{table}.id")).is_in(keys)).get::<JsonRow>().await?;
        let mut by_id: std::collections::HashMap<String, Map<String, Value>> = found.into_iter().map(|JsonRow(r)| (r.get("id").map(scalar_text).unwrap_or_default(), r)).collect();
        let mut rows: Vec<Map<String, Value>> = ids.iter().filter_map(|id| by_id.remove(&scalar_text(id))).map(|r| self.visible_row(r)).collect();
        let shown = self.relation_values(cols, &rows).await?;
        for (field, values) in shown {
            for (row, value) in rows.iter_mut().zip(values) {
                if let Some(value) = value.as_ref().filter(|v| v.is_array()) {
                    // Os vinculos: o texto deles e da propria coluna.
                    row.insert(field.clone(), value.clone());
                } else if let Some(value) = value {
                    row.insert(format!("{EXPORT_SHOWN}{field}"), value);
                }
            }
        }
        Ok(rows)
    }

    /// O HTML de cada celula de uma linha (o `formatCell` da impressao), com as relacoes.
    pub(crate) async fn print_rows(&mut self, max: u64, cols: &[Col]) -> laravel::Result<(Vec<Value>, bool)> {
        let base = self.base_query().await?;
        let query = self.ordered(base).await?;
        let mut rows: Vec<Map<String, Value>> = query.limit(max + 1).get::<JsonRow>().await?.into_iter().map(|JsonRow(r)| self.visible_row(r)).collect();
        let truncated = rows.len() as u64 > max;
        rows.truncate(max as usize);
        let shown = self.relation_values(cols, &rows).await?;
        let out = rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let cells: Vec<String> = cols
                    .iter()
                    .map(|c| {
                        let raw = row.get(&c.field).cloned().unwrap_or(Value::Null);
                        let display = shown.get(&c.field).and_then(|v| v[i].clone()).unwrap_or(raw);
                        render::cell(c, &display, row)
                    })
                    .collect();
                json!({ "cells": cells, "style": render::row_style(&self.cfg, row) })
            })
            .collect();
        Ok((out, truncated))
    }

    /// As linhas que os hooks da tela nao deixam excluir: (id, motivo).
    async fn blocked_rows(&self, keys: &[db::Value<'static>], request: &Request) -> laravel::Result<Vec<(String, String)>> {
        let Some(hooks) = self.screen.hooks.clone() else { return Ok(Vec::new()) };
        let table = self.cfg.table.clone();
        let rows = db::table(table.as_str()).filter(col(format!("{table}.id")).is_in(keys.to_vec())).get::<JsonRow>().await?;
        let ctx = crate::hooks::HookContext { screen: &self.screen.key, table: &table, request };
        let mut out = Vec::new();
        for JsonRow(row) in rows {
            if let Some(reason) = crate::hooks::delete_refusal(Some(hooks.as_ref()), &ctx, &row).await {
                out.push((row.get("id").map(scalar_text).unwrap_or_default(), reason));
            }
        }
        Ok(out)
    }

    // ── Um registro pela chave (scopedQuery) ────────────────────────────────

    /// A consulta de UM registro (`scopedQuery` do PHP): a empresa ativa e os filtros travados,
    /// SEM a busca e os filtros da listagem; sem a lixeira (`with_trashed`: com ela). Toda acao
    /// sobre um id que vem do cliente passa por aqui.
    pub(crate) fn scoped_query(&self, with_trashed: bool) -> db::Builder {
        let table = self.cfg.table.clone();
        let mut query = db::table(table.as_str());
        if let Some((field, company)) = &self.scope {
            query = query.filter(col(format!("{table}.{field}")).eq(*company));
        }
        if let Some(locked) = crate::details::locked_condition(&self.screen, &self.cfg, true) {
            query = query.filter(locked);
        }
        if self.cfg.soft_deletes() && !with_trashed {
            query = query.filter(col(format!("{table}.deleted_at")).is_null());
        }
        query
    }

    /// O registro `id` pela consulta escopada (sem as colunas negadas), ou None.
    pub(crate) async fn scoped_find(&self, id: &str, with_trashed: bool) -> laravel::Result<Option<Map<String, Value>>> {
        let table = self.cfg.table.clone();
        let Some(key) = filters::bind(self.cfg.column_type("id").unwrap_or("bigint"), id) else { return Ok(None) };
        let found = self.scoped_query(with_trashed).filter(col(format!("{table}.id")).eq(key)).first::<JsonRow>().await?;
        Ok(found.map(|JsonRow(row)| self.visible_row(row)))
    }

    /// A linha e uma que esta tela lista (`reaches`): a empresa e as travas; uma da lixeira conta
    /// onde a tela oferece a lixeira (a lixeira do Livewire tambem expande as linhas).
    pub(crate) async fn reaches(&self, id: &str) -> laravel::Result<bool> {
        let with_trashed = self.cfg.allows("restore") && self.cfg.soft_deletes();
        Ok(self.scoped_find(id, with_trashed).await?.is_some())
    }

    // ── O searchdropdown (form e filtro) ────────────────────────────────────

    /// As opcoes de um searchdropdown no modo model: a tabela de `colsSDModel`
    /// (`Customer` → `customers`) ou `colsSdTable`, com as colunas conferidas.
    pub async fn lookup(&mut self, field: &str, query: &str, context: &Map<String, Value>, for_filter: bool) -> laravel::Result<Vec<Value>> {
        let Some(c) = self.cfg.find(field).cloned() else { return Ok(Vec::new()) };
        if for_filter {
            for (k, v) in context {
                self.filters.insert(k.clone(), v.clone());
            }
        }
        let first = |keys: &[&str]| keys.iter().map(|k| c.text(k)).find(|s| !s.is_empty());
        let settings = crate::form::sd_settings(&c);
        let masks = [c.text("colsSDMaskOne"), c.text("colsSDMaskTwo"), c.text("colsSDMaskThree")];
        let limit = c.get("colsSDLimit").or_else(|| c.get("colsSdLimit")).map_or(15, |v| php::float_of(v) as u64).clamp(1, 100);
        if settings.service {
            // A fonte registrada pelo app (`.lookup_source`); a chave da config e entregue a ela.
            if query.is_empty() && c.get("colsSDInitWithData").is_some_and(|v| !render::php_truthy(v)) {
                return Ok(Vec::new());
            }
            let Some((source, key)) = crate::sd::find(&settings.target) else {
                tracing::warn!(field, target = %settings.target, "ptah: searchdropdown service without a registered source (lookup_source)");
                return Ok(Vec::new());
            };
            let items = source.search(query, &key).await?;
            return Ok(items
                .into_iter()
                .take(limit as usize)
                .map(|mut item| {
                    item.label = crate::sd::apply(&item.label, &masks[0]);
                    item.label_two = item.label_two.map(|l| crate::sd::apply(&l, &masks[1]));
                    item.label_three = item.label_three.map(|l| crate::sd::apply(&l, &masks[2]));
                    item.to_json()
                })
                .collect());
        }
        let label = settings.label.clone();
        let value = settings.value.clone();
        let order = first(&["colsSDOrder", "colsSDOrderBy", "colsSdOrderBy"]).unwrap_or_else(|| format!("{label} ASC"));
        let Some(table) = crate::form::sd_table(&mut self.catalog, &c).await? else { return Ok(Vec::new()) };
        // `colsSDLabel` pode passar por uma relacao (`user.name`, `a.b.nome`): o ultimo pedaco e a
        // coluna da tabela relacionada; o resto, o caminho (resolvido como o `colsRelacao`).
        let Some(shown) = crate::form::sd_column(&mut self.catalog, &table, &label).await? else { return Ok(Vec::new()) };
        if !is_plain(&value) || !self.catalog.has_column(&table, &value).await? {
            return Ok(Vec::new());
        }

        // Cascata: o filho depende do valor do pai (o filtro no painel, o campo no form).
        let source = if for_filter { self.filters.clone() } else { context.clone() };
        let depends = c.text("colsSDDependsOn");
        let mut builder = db::table(table.as_str());
        if let Some(condition) = sd_company_scope(&mut self.catalog, &self.cfg, self.company, &table).await? {
            builder = builder.filter(condition);
        }
        if !depends.is_empty() {
            let parent = source.get(&depends).cloned().unwrap_or(Value::Null);
            if filters::empty_value(&parent) {
                return Ok(Vec::new());
            }
            let filter_column = Some(c.text("colsSDFilterColumn")).filter(|s| !s.is_empty()).unwrap_or(depends);
            let Some(kind) = self.catalog.column_type(&table, &filter_column).await? else { return Ok(Vec::new()) };
            builder = builder.filter(match &parent {
                Value::Array(items) => filters::array_condition(col(format!("{table}.{filter_column}")), &kind, "IN", &Value::Array(filter_value_list(items).into_iter().map(Value::String).collect())).unwrap_or_else(filters::never),
                other => filters::text_condition(col(format!("{table}.{filter_column}")), &kind, "=", other).unwrap_or_else(filters::never),
            });
        }
        if query.is_empty() && c.get("colsSDInitWithData").is_some_and(|v| !render::php_truthy(v)) {
            return Ok(Vec::new());
        }
        // Os filtros fixos (colsSDFilters).
        for (column, op, v) in sd_filters(c.get("colsSDFilters")) {
            let Some(kind) = self.catalog.column_type(&table, &column).await? else { continue };
            let target = col(format!("{table}.{column}"));
            let cond = if op == "LIKE" { filters::text_condition(target, &kind, "LIKE", &v) } else { filters::text_condition(target, &kind, &op, &v) };
            builder = builder.filter(cond.unwrap_or_else(filters::never));
        }
        if !query.is_empty() {
            let mut any = vec![shown.contains(&table, query)];
            let extra: Vec<String> = match c.get("colsSDArraySearch") {
                Some(Value::Array(a)) => a.iter().map(scalar_text).collect(),
                Some(Value::String(s)) => s.split(',').map(|p| p.trim().to_owned()).collect(),
                _ => Vec::new(),
            };
            for column in extra {
                if is_plain(&column) && self.catalog.has_column(&table, &column).await? {
                    any.push(col(format!("{table}.{column}")).contains(query));
                }
            }
            builder = builder.filter(db::any(any));
        }
        let (order_col, order_dir) = order.split_once(' ').map_or((order.clone(), "ASC".to_owned()), |(c, d)| (c.to_owned(), d.trim().to_uppercase()));
        // Uma relacao nao ordena sem JOIN: com o rotulo por relacao e a ordem por caminho, o valor.
        let order_col = if is_plain(&order_col) && self.catalog.has_column(&table, &order_col).await? {
            order_col
        } else if let crate::form::SdColumn::Plain(plain) = &shown {
            plain.clone()
        } else {
            value.clone()
        };
        builder = builder.order_by(if order_dir == "DESC" { col(format!("{table}.{order_col}")).desc() } else { col(format!("{table}.{order_col}")).asc() });
        let mut extras: Vec<(String, crate::form::SdColumn)> = Vec::new();
        for (key, cfg_key) in [("labelTwo", "colsSDLabelTwo"), ("labelThree", "colsSDLabelThree")] {
            let name = c.text(cfg_key);
            if name.is_empty() {
                continue;
            }
            if let Some(column) = crate::form::sd_column(&mut self.catalog, &table, &name).await? {
                extras.push((key.to_owned(), column));
            }
        }
        let mut select = vec![value.clone()];
        for column in std::iter::once(&shown).chain(extras.iter().map(|(_, c)| c)) {
            let needed = column.select_column();
            if !select.contains(&needed) {
                select.push(needed);
            }
        }
        let qualified: Vec<_> = select.iter().map(|s| col(format!("{table}.{s}")).alias(s)).collect();
        let rows: Vec<Map<String, Value>> = builder.select(qualified).limit(limit).get::<JsonRow>().await?.into_iter().map(|JsonRow(r)| r).collect();
        let labels = shown.values(&rows).await?;
        let mut extra_values = Vec::new();
        for (key, column) in &extras {
            extra_values.push((key.clone(), column.values(&rows).await?));
        }
        Ok(rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let mut item = Map::new();
                item.insert("value".into(), r.get(&value).cloned().unwrap_or(Value::Null));
                // As mascaras dos rotulos (colsSDMaskOne/Two/Three: cpf, cnpj, money, phone, date).
                item.insert("label".into(), Value::String(crate::sd::apply(&labels[i].as_ref().map(scalar_text).unwrap_or_default(), &masks[0])));
                for (key, values) in &extra_values {
                    let mask = if key == "labelTwo" { &masks[1] } else { &masks[2] };
                    item.insert(key.clone(), Value::String(crate::sd::apply(&values[i].as_ref().map(scalar_text).unwrap_or_default(), mask)));
                }
                Value::Object(item)
            })
            .collect())
    }

    /// "Filtrar por este valor": o valor do REGISTRO (pela consulta da listagem) vira o filtro
    /// da coluna. False quando a celula nao pode filtrar.
    pub async fn filter_by_cell(&mut self, row: &Value, field: &str) -> laravel::Result<bool> {
        let Some(c) = self.cfg.find(field).cloned() else { return Ok(false) };
        // Uma coluna de JOIN (`colsSource`) filtra pelo alias da linha, como no PHP (era 422).
        if !self.field_is_filterable(field) || !cell_filterable(&c) {
            return Ok(false);
        }
        let table = self.cfg.table.clone();
        let kind = self.cfg.column_type("id").unwrap_or("bigint").to_owned();
        let Some(id) = filters::bind(&kind, &scalar_text(row)) else { return Ok(false) };
        let record = self.base_query().await?.filter(col(format!("{table}.id")).eq(id)).first::<JsonRow>().await?;
        let Some(JsonRow(record)) = record else { return Ok(false) };
        let raw = record.get(field).cloned().unwrap_or(Value::Null);
        self.filters.remove(field);
        self.operators.remove(field);
        if raw.is_null() || raw.as_str() == Some("") {
            self.operators.insert(field.into(), Value::String("IS NULL".into()));
        } else if matches!(c.kind.as_str(), "date" | "datetime" | "datetime-local") {
            let Some(day) = php::parse_datetime(&scalar_text(&raw)) else { return Ok(false) };
            let day = day.date().to_string();
            self.date_ranges.insert(format!("{field}_start"), Value::String(day.clone()));
            self.date_ranges.insert(format!("{field}_end"), Value::String(day));
        } else if c.kind == "select" {
            self.filters.insert(field.into(), Value::String(render::php_string(&raw)));
            self.operators.insert(field.into(), Value::String("=".into()));
        } else if c.cents() && php::value_is_numeric(&raw) {
            self.filters.insert(field.into(), Value::String(crate::mask::from_cents(php::float_of(&raw) as i64)));
            self.operators.insert(field.into(), Value::String("=".into()));
        } else if matches!(raw, Value::String(_) | Value::Number(_) | Value::Bool(_)) {
            self.filters.insert(field.into(), Value::String(scalar_text(&raw)));
            self.operators.insert(field.into(), Value::String("=".into()));
        } else {
            return Ok(false);
        }
        self.url_filters.clear();
        self.page = 1;
        Ok(true)
    }
}

// ── Utilitarios ─────────────────────────────────────────────────────────────

/// A celula pode virar filtro: coluna filtravel da tabela ou de um JOIN (`colsSource`, o alias
/// vem na linha), como o `filterByCell` do PHP.
pub(crate) fn cell_filterable(c: &Col) -> bool {
    c.filterable && (c.real || c.source().is_some())
}

/// O prefixo da chave do valor mostrado de uma relacao na linha exportada.
pub(crate) const EXPORT_SHOWN: &str = "\u{1}shown:";

/// O agregado do subtotal de cada coluna totalizada: o PRIMEIRO totalizador do campo
/// (`totalsByField` do PHP — o subtotal e um por coluna), ja pronto para somar linhas.
pub fn break_totals(config: &[(String, String)]) -> Vec<(String, Aggregate)> {
    let mut out: Vec<(String, Aggregate)> = Vec::new();
    for (field, name) in config {
        if out.iter().any(|(f, _)| f == field) {
            continue;
        }
        if let Some(aggregate) = Aggregate::new(name) {
            out.push((field.clone(), aggregate));
        }
    }
    out
}

/// `sdCompanyScope`: o searchdropdown so oferece linhas da empresa ativa (ou sem empresa: um
/// catalogo comum), quando a tabela dele tem a coluna `companyField` da tela. O que esta na lixeira
/// tambem nao e uma opcao.
pub(crate) async fn sd_company_scope(catalog: &mut Catalog, cfg: &ScreenConfig, company: Option<i64>, table: &str) -> laravel::Result<Option<Condition>> {
    let deleted = format!("{table}.deleted_at");
    let alive = catalog.has_column(table, "deleted_at").await?.then(|| col(deleted).is_null());
    let Some(company) = company else { return Ok(alive) };
    let field = cfg.key("companyField").map(scalar_text).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "company_id".into());
    if !is_plain(&field) || !catalog.has_column(table, &field).await? {
        return Ok(alive);
    }
    let qualified = format!("{table}.{field}");
    let same = col(qualified.clone()).eq(company) | col(qualified).is_null();
    Ok(Some(match alive {
        Some(alive) => alive & same,
        None => same,
    }))
}

/// `colsSelect` como lista `[{label, value}]`.
pub fn options(c: &Col) -> Option<Vec<Value>> {
    c.options.as_ref().map(|o| o.iter().map(|(label, value)| json!({ "label": label, "value": value })).collect())
}

/// `preg_replace('/_(start|end|from|to)$/', '', $key)`.
pub fn base_field(key: &str) -> String {
    ["_start", "_end", "_from", "_to"].iter().find_map(|s| key.strip_suffix(s)).unwrap_or(key).to_owned()
}

/// `filterValueList`: escalares, sem vazio nem sentinela, sem repetir, ate FILTER_LIST_MAX.
pub fn filter_value_list(raw: &[Value]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in raw {
        if !matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_)) {
            continue;
        }
        let v = scalar_text(v);
        if v.is_empty() || v == FILTER_EMPTY || v == FILTER_FILLED || out.contains(&v) {
            continue;
        }
        out.push(v);
        if out.len() >= FILTER_LIST_MAX {
            break;
        }
    }
    out
}

/// `colsSDFilters`: um JSON de objetos, uma lista de triplas ou um mapa; colunas e operadores conferidos.
pub(crate) fn sd_filters(raw: Option<&Value>) -> Vec<(String, String, Value)> {
    let raw = match raw {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
        Some(other) => other.clone(),
        None => Value::Null,
    };
    let mut triples = Vec::new();
    match raw {
        Value::Object(map) => {
            for (k, v) in map {
                triples.push((k, "=".to_owned(), v));
            }
        }
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Object(o) if o.contains_key("field") => triples.push((
                        o.get("field").map(scalar_text).unwrap_or_default(),
                        o.get("op").map_or_else(|| "=".to_owned(), scalar_text),
                        o.get("value").cloned().unwrap_or(Value::Null),
                    )),
                    Value::Array(t) if t.len() == 3 => triples.push((scalar_text(&t[0]), scalar_text(&t[1]), t[2].clone())),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    triples
        .into_iter()
        .map(|(c, op, v)| (c, if op.eq_ignore_ascii_case("LIKE") { "LIKE".to_owned() } else { op }, v))
        .filter(|(c, op, _)| is_plain(c) && ["=", "!=", ">", ">=", "<", "<=", "LIKE"].contains(&op.as_str()))
        .collect()
}

fn object(value: Option<&Value>) -> Map<String, Value> {
    value.and_then(Value::as_object).cloned().unwrap_or_default()
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
}

/// `array_filter` do PHP: tira null, false, 0, "", "0" e [].
pub fn php_array_filter(map: &Map<String, Value>) -> Map<String, Value> {
    map.iter().filter(|(_, v)| render::php_truthy(v)).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// O `array_filter($x, fn ($v) => $v !== null && $v !== '')` do `state()`.
fn non_empty_entries(map: &Map<String, Value>) -> Map<String, Value> {
    map.iter().filter(|(_, v)| !v.is_null() && v.as_str() != Some("")).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// `col("t.*")` como selecao.
trait StarSelection {
    fn alias_star(self) -> db::Selection;
}

impl StarSelection for db::Expr {
    fn alias_star(self) -> db::Selection {
        self.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtotal_da_quebra_com_o_agregado_do_totalizador() {
        let config: Vec<(String, String)> = [("total_cents", "sum"), ("id", "count"), ("total_cents", "avg"), ("discount", "max"), ("x", "median")]
            .iter()
            .map(|(f, a)| ((*f).to_owned(), (*a).to_owned()))
            .collect();
        let mut totals = break_totals(&config);
        // Um por coluna (o primeiro): a media de total_cents nao vira subtotal; `median` nao existe.
        assert_eq!(totals.iter().map(|(f, a)| (f.as_str(), a.kind)).collect::<Vec<_>>(), [("total_cents", aggregate::Kind::Sum), ("id", aggregate::Kind::Count), ("discount", aggregate::Kind::Max)]);
        for row in [json!({"id": 7, "total_cents": 100, "discount": "1.50"}), json!({"id": 11, "total_cents": 250, "discount": null})] {
            for (field, agg) in &mut totals {
                agg.push(&row[field.as_str()]);
            }
        }
        assert_eq!(totals[0].1.value(), json!(350));
        assert_eq!(totals[1].1.value(), json!(2), "contagem, nao a soma dos ids (18)");
        assert_eq!(totals[2].1.value(), json!(1.5));
    }

    #[test]
    fn celula_de_join_vira_filtro() {
        let columns: Vec<(String, String, String)> = vec![("id".into(), "bigint".into(), "NO".into()), ("code".into(), "text".into(), "NO".into())];
        let cfg = config::build(&crate::screens::Screen::new("s", "sales"), &columns, json!({"cols": [
            {"colsNomeFisico": "code", "colsIsFilterable": true},
            {"colsNomeFisico": "zone_name", "colsSource": "zones.name", "colsIsFilterable": true},
            {"colsNomeFisico": "agent_zone", "colsRelacaoNested": "agent.zone.name", "colsIsFilterable": true},
        ]}));
        let by = |f: &str| cell_filterable(cfg.find(f).unwrap());
        assert!(by("code"));
        assert!(by("zone_name"), "a coluna do JOIN filtra pelo alias (o PHP; era 422)");
        assert!(!by("agent_zone"), "a relacao aninhada nao e coluna");
    }

    #[test]
    fn listas_e_chaves() {
        assert_eq!(base_field("ordered_at_start"), "ordered_at");
        assert_eq!(base_field("due_to"), "due");
        assert_eq!(filter_value_list(&[json!("a"), json!(""), json!("a"), json!(FILTER_EMPTY), json!(2), json!({"x": 1})]), ["a", "2"]);
        let filtered = php_array_filter(json!({"a": "x", "b": "", "c": "0", "d": 0, "e": [], "f": ["1"], "g": null}).as_object().unwrap());
        assert_eq!(filtered.keys().collect::<Vec<_>>(), ["a", "f"]);
        let sd = sd_filters(Some(&json!("[{\"field\":\"active\",\"value\":true},{\"field\":\"x;drop\",\"value\":1},{\"field\":\"kind\",\"op\":\"like\",\"value\":\"a\"}]")));
        assert_eq!(sd.len(), 2);
        assert_eq!(sd[1].1, "LIKE");
        assert_eq!(sd_filters(Some(&json!({"status": "a"})))[0], ("status".to_owned(), "=".to_owned(), json!("a")));
    }
}
