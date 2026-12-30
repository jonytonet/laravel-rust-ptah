//! O editor visual da config de uma tela (a engrenagem da listagem, `admin/crud-config` do
//! @ptah-ui/kit): o `CrudConfigApiController` do ptah PHP com o componente `CrudConfig` que ele roda.
//!
//! Sem estado entre dois pedidos, como no PHP headless: o cliente guarda o documento que esta
//! editando e o manda a cada clique; cada pedido le a config gravada, poe o documento por cima,
//! roda UMA das acoes do editor (os botoes do Blade) e devolve o documento novo. As regras
//! (os padroes de uma coluna nova, as do JOIN, a guarda de JOIN repetido, o merge com a config
//! gravada, a validacao do esquema) sao as do componente do PHP.
//!
//! A tela e endereçada pela chave registrada (nunca por um model vindo do cliente): o gate e a
//! leitura da tela primeiro, depois o gate do editor (`ptah::can_manage_config`: MASTER ou `read`
//! em `crud.config` com o modulo de permissoes; sem ele, `PTAH_CONFIG_EDITOR`).

use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::config::scalar_text;
use crate::crud_store::{self, php_empty};
use crate::gate::{self, Action};
use crate::lang::{t, tr};
use crate::render::php_truthy;
use crate::screens::{self, Screen};
use crate::{listing_charts, listing_tabs};

/// As listas do documento.
const LISTS: [&str; 5] = ["columns", "customFilters", "conditionStyles", "joins", "notificationRules"];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Str,
    Bool,
    Int,
}

/// As configuracoes escalares do editor (abas Geral, Permissoes e Hooks), com o tipo.
const SETTINGS: [(&str, Kind); 55] = [
    ("displayName", Kind::Str),
    ("displayNameSingular", Kind::Str),
    ("displayNameGender", Kind::Str),
    ("configLinkLinha", Kind::Str),
    ("urlFiltersTitle", Kind::Str),
    ("tabsText", Kind::Str),
    ("chartsText", Kind::Str),
    ("tableClass", Kind::Str),
    ("theadClass", Kind::Str),
    ("uiCompactMode", Kind::Bool),
    ("uiStickyHeader", Kind::Bool),
    ("uiCopyCell", Kind::Bool),
    ("groupBy", Kind::Str),
    ("groupBreak", Kind::Str),
    ("groupBreakPeriod", Kind::Str),
    ("detailModel", Kind::Str),
    ("detailForeignKey", Kind::Str),
    ("detailTitle", Kind::Str),
    ("cacheEnabled", Kind::Bool),
    ("cacheTtl", Kind::Int),
    ("exportAsyncThreshold", Kind::Int),
    ("exportMaxRows", Kind::Int),
    ("exportOrientation", Kind::Str),
    ("broadcastEnabled", Kind::Bool),
    ("broadcastChannel", Kind::Str),
    ("broadcastEvent", Kind::Str),
    ("broadcastType", Kind::Str),
    ("broadcastPerCompany", Kind::Bool),
    ("featureImport", Kind::Bool),
    ("featureImportMode", Kind::Str),
    ("featureImportKey", Kind::Str),
    ("featureFormDraft", Kind::Bool),
    ("featureConflictCheck", Kind::Bool),
    ("featureCompare", Kind::Bool),
    ("featureHistory", Kind::Bool),
    ("featureAttachments", Kind::Bool),
    ("kanbanField", Kind::Str),
    ("calendarStart", Kind::Str),
    ("calendarEnd", Kind::Str),
    ("permissionCreate", Kind::Str),
    ("permissionEdit", Kind::Str),
    ("permissionDelete", Kind::Str),
    ("permissionExport", Kind::Str),
    ("permissionRestore", Kind::Str),
    ("permissionIdentifier", Kind::Str),
    ("showCreateButton", Kind::Bool),
    ("showEditButton", Kind::Bool),
    ("showDeleteButton", Kind::Bool),
    ("showTrashButton", Kind::Bool),
    ("hookBeforeCreate", Kind::Str),
    ("hookAfterCreate", Kind::Str),
    ("hookBeforeUpdate", Kind::Str),
    ("hookAfterUpdate", Kind::Str),
    ("hookBeforeDelete", Kind::Str),
    ("hookAfterDelete", Kind::Str),
];

fn settings_list() -> &'static [(&'static str, Kind)] {
    &SETTINGS
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Section {
    Field,
    Action,
    Join,
    Notification,
    Filter,
    Style,
}

impl Section {
    fn has_editing(self) -> bool {
        !matches!(self, Section::Filter | Section::Style)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Arg {
    None,
    Index,
    Order,
}

/// As acoes que esta API roda (cada botao do editor), com a secao e o argumento.
const ACTIONS: [(&str, Section, Arg); 24] = [
    ("addField", Section::Field, Arg::None),
    ("editField", Section::Field, Arg::Index),
    ("updateField", Section::Field, Arg::None),
    ("cancelEditField", Section::Field, Arg::None),
    ("removeField", Section::Field, Arg::Index),
    ("moveFieldUp", Section::Field, Arg::Index),
    ("moveFieldDown", Section::Field, Arg::Index),
    ("reorderFields", Section::Field, Arg::Order),
    ("addAction", Section::Action, Arg::None),
    ("editAction", Section::Action, Arg::Index),
    ("cancelEditAction", Section::Action, Arg::None),
    ("removeAction", Section::Action, Arg::Index),
    ("addJoin", Section::Join, Arg::None),
    ("editJoin", Section::Join, Arg::Index),
    ("cancelEditJoin", Section::Join, Arg::None),
    ("removeJoin", Section::Join, Arg::Index),
    ("addNotificationRule", Section::Notification, Arg::None),
    ("editNotificationRule", Section::Notification, Arg::Index),
    ("cancelEditNotificationRule", Section::Notification, Arg::None),
    ("removeNotificationRule", Section::Notification, Arg::Index),
    ("addCustomFilter", Section::Filter, Arg::None),
    ("removeCustomFilter", Section::Filter, Arg::Index),
    ("addConditionStyle", Section::Style, Arg::None),
    ("removeConditionStyle", Section::Style, Arg::Index),
];

/// Os valores dos selects do editor, como a view do Blade os lista.
fn choices() -> Value {
    let mut types: Vec<String> = ["text", "number", "date", "datetime", "select", "searchdropdown", "manytomany", "boolean", "textarea", "richtext", "repeater"].map(str::to_owned).to_vec();
    types.extend(crate::plugin::type_names());
    json!({
        "fieldTypes": types,
        "aligns": ["text-start", "text-center", "text-end"],
        "renderers": ["", "badge", "pill", "boolean", "money", "date", "datetime", "link", "image", "truncate", "number", "filesize", "duration", "code", "color", "progress", "rating", "qrcode"],
        "badgeColors": ["green", "yellow", "red", "blue", "indigo", "purple", "pink", "gray"],
        "currencies": ["BRL", "USD", "EUR"],
        "progressColors": ["indigo", "green", "blue", "yellow", "red", "purple"],
        "durationUnits": ["minutes", "seconds"],
        "masks": ["", "money_brl", "money_usd", "percent", "cpf", "cnpj", "rg", "pis", "ncm", "ean13", "phone", "cep", "plate", "credit_card", "date", "datetime", "time", "integer", "uppercase"],
        "maskTransforms": ["", "money_to_float", "digits_only", "plate_clean", "date_br_to_iso", "date_iso_to_br", "uppercase", "lowercase", "trim"],
        "validationRules": ["email", "url", "integer", "numeric", "cpf", "cnpj", "phone", "alpha", "alphanum", "ncm"],
        "validationParams": ["min", "max", "minLength", "maxLength", "regex", "digits", "digitsBetween", "after", "before", "dateFormat", "confirmed", "unique", "in", "notIn"],
        "sdModes": ["model", "service"],
        "sdStartList": ["bottom", "top"],
        "sdMasks": ["defaultMask", "cnpj", "cpf", "money", "phone", "date"],
        "totalizerFunctions": ["sum", "avg", "count", "min", "max"],
        "actionTypes": ["link", "livewire", "javascript"],
        "actionColors": ["primary", "success", "danger", "warning", "info", "secondary"],
        "filterTypes": ["text", "number", "date", "select"],
        "filterOperators": ["=", "LIKE", ">", "<", ">=", "<="],
        "aggregates": ["", "SUM", "COUNT", "AVG", "MAX", "MIN"],
        "styleOperators": ["==", "!=", ">", "<", ">=", "<="],
        "joinTypes": ["left", "inner"],
        "genders": ["m", "f"],
        "groupBreakPeriods": ["", "day", "month", "year"],
        "exportOrientations": ["landscape", "portrait"],
        "broadcastTypes": ["private", "presence", "public"],
        "importModes": ["create", "upsert"],
        "notificationEvents": ["created", "updated", "deleted"],
        "notificationTypes": ["info", "success", "warning", "danger"],
        "notificationAudiences": ["user", "role", "staff"],
    })
}

/// `BroadcastListener::TYPES`.
const BROADCAST_TYPES: [(&str, &str); 3] = [("public", "echo"), ("private", "echo-private"), ("presence", "echo-presence")];

// ── O editor (o estado do componente CrudConfig) ─────────────────────────────

#[derive(Debug, Clone)]
pub(crate) struct Editor {
    /// A rota da config (`''`: a global).
    route: String,
    /// O `crud` da config (o nome do model no PHP), senao o da tabela.
    entity: String,
    fields: Vec<Value>,
    filters: Vec<Value>,
    styles: Vec<Value>,
    joins: Vec<Value>,
    rules: Vec<Value>,
    settings: Map<String, Value>,
    forms: [Map<String, Value>; 6],
    editing: [i64; 6],
    /// `ptah.crud.form_draft` (o padrao do host para `formDraft.enabled`).
    form_draft_default: bool,
    /// `ptah.crud.conflict_check` (o padrao do host para `conflictCheck.enabled`).
    pub(crate) conflict_default: bool,
    /// `ptah.crud.compare` (o padrao do host para `compare.enabled`).
    pub(crate) compare_default: bool,
    /// A tabela tem a chave `id` (o placeholder `%id%` das notificacoes).
    has_id: bool,
    /// O erro do `addJoin` (o flash `joinError` do Livewire).
    join_error: Option<String>,
}

fn slot(section: Section) -> usize {
    section as usize
}

fn obj(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

/// `(string) ($x ?? '')` de uma chave.
fn s(map: &Map<String, Value>, key: &str) -> String {
    match map.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::Bool(true)) => "1".into(),
        Some(Value::Bool(false)) => String::new(),
        Some(v) if v.is_array() || v.is_object() => String::new(),
        Some(v) => scalar_text(v),
    }
}

/// `array_merge($a, $b)` de dois objetos (a posicao da primeira ocorrencia fica).
fn merge(a: &Map<String, Value>, b: &Map<String, Value>) -> Map<String, Value> {
    let mut out = a.clone();
    for (k, v) in b {
        out.insert(k.clone(), v.clone());
    }
    out
}

fn as_list(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Object(map)) => map.values().cloned().collect(),
        _ => Vec::new(),
    }
}

/// `$x ?: null` de um texto (o PHP trata "" e "0" como falsos).
fn or_null(text: &str) -> Value {
    if text.is_empty() || text == "0" { Value::Null } else { json!(text) }
}

/// `CrudConfig::hookText`: a forma de objeto `{handler|code}` vira o texto.
fn hook_text(declaration: Option<&Value>) -> String {
    match declaration {
        Some(Value::Object(o)) => match o.get("handler").filter(|v| !v.is_null()).or_else(|| o.get("code")) {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        },
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

/// `parseColsSelect`: `"rotulo;valor;;rotulo2;valor2"` → `{rotulo: valor}` (na ordem).
fn parse_cols_select(raw: &str) -> Map<String, Value> {
    let mut map = Map::new();
    if raw.is_empty() {
        return map;
    }
    for pair in raw.split(";;") {
        if let Some((label, value)) = pair.split_once(';')
            && !label.is_empty()
        {
            map.insert(label.to_owned(), json!(value));
        }
    }
    map
}

impl Editor {
    pub(crate) fn new(model: &str, route: &str, form_draft_default: bool, has_id: bool) -> Self {
        let mut settings = Map::new();
        for (name, kind) in settings_list() {
            let value = match (*name, kind) {
                ("displayNameGender", _) => json!("m"),
                ("featureImportMode", _) => json!("create"),
                ("featureHistory" | "featureConflictCheck" | "featureAttachments" | "cacheEnabled" | "uiStickyHeader" | "uiCopyCell", _) => json!(true),
                ("showCreateButton" | "showEditButton" | "showDeleteButton" | "showTrashButton", _) => json!(true),
                ("cacheTtl", _) => json!(300),
                ("exportAsyncThreshold", _) => json!(1000),
                ("exportMaxRows", _) => json!(10000),
                ("exportOrientation", _) => json!("landscape"),
                ("broadcastType", _) => json!("public"),
                (_, Kind::Bool) => json!(false),
                (_, Kind::Int) => json!(0),
                (_, Kind::Str) => json!(""),
            };
            settings.insert((*name).to_owned(), value);
        }
        Self {
            route: route.to_owned(),
            entity: crate::config_cli::model_from_table(model),
            fields: Vec::new(),
            filters: Vec::new(),
            styles: Vec::new(),
            joins: Vec::new(),
            rules: Vec::new(),
            settings,
            forms: Default::default(),
            editing: [-1; 6],
            form_draft_default,
            conflict_default: true,
            compare_default: false,
            has_id,
            join_error: None,
        }
    }

    fn set(&mut self, key: &str, value: Value) {
        self.settings.insert(key.to_owned(), value);
    }

    fn st(&self, key: &str) -> String {
        s(&self.settings, key)
    }

    fn flag(&self, key: &str) -> bool {
        self.settings.get(key).is_some_and(|v| v.as_bool().unwrap_or(false))
    }

    fn int(&self, key: &str) -> i64 {
        self.settings.get(key).and_then(Value::as_i64).unwrap_or(0)
    }

    fn default_identifier(&self) -> String {
        format!("page{}", self.entity.rsplit(['\\', '/']).next().unwrap_or_default())
    }

    /// `loadFromDb`: a config gravada no estado do editor (sem config: os padroes).
    pub(crate) fn load(&mut self, stored: Option<&Value>) {
        let Some(cfg) = stored.and_then(Value::as_object) else { return };
        if let Some(crud) = cfg.get("crud").filter(|v| v.is_string()).map(scalar_text).filter(|c| !c.is_empty()) {
            self.entity = crud;
        }

        // As colunas: colsSelect vira o texto editavel ("rotulo;valor;;...").
        let mut cols = as_list(cfg.get("cols"));
        for col in cols.iter_mut() {
            let Some(c) = col.as_object_mut() else { continue };
            if matches!(c.get("colsSelect"), Some(Value::Object(_) | Value::Array(_))) {
                let options = crate::config::select_options(c.get("colsSelect"), crate::config::option_order(&Value::Object(c.clone())).as_ref()).unwrap_or_default();
                let text: Vec<String> = options.iter().map(|(label, value)| format!("{label};{value}")).collect();
                c.insert("colsSelect".into(), json!(text.join(";;")));
            }
            // A ordem ja esta no texto; o `build` a grava de novo. O documento do PHP nao tem a chave.
            c.remove("colsSelectOrder");
        }
        // O totalizador: o que o rodape le e `totalizadores.columns` da tela.
        let mut totals: Vec<(String, String)> = Vec::new();
        for tot in as_list(cfg.get("totalizadores").and_then(|t| t.get("columns"))) {
            if let Some(o) = tot.as_object()
                && !php_empty(o.get("field"))
            {
                totals.push((s(o, "field"), o.get("aggregate").filter(|v| !v.is_null()).map_or_else(|| "sum".to_owned(), scalar_text)));
            }
        }
        for col in cols.iter_mut() {
            let Some(c) = col.as_object_mut() else { continue };
            let field = s(c, "colsNomeFisico");
            c.remove("totalizadorFormat");
            c.remove("totalizadorLabel");
            let found = totals.iter().rev().find(|(f, _)| *f == field);
            c.insert("totalizadorEnabled".into(), json!(found.is_some()));
            c.insert("totalizadorType".into(), json!(found.map_or("sum", |(_, a)| a.as_str())));
        }
        self.fields = cols;

        self.filters = as_list(cfg.get("customFilters"));
        self.styles = as_list(cfg.get("contitionStyles"));
        self.joins = as_list(cfg.get("joins"));
        self.rules = as_list(cfg.get("notifications").and_then(|n| n.get("rules")));

        let sub = |key: &str| cfg.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
        self.set("displayName", json!(s(cfg, "displayName")));
        self.set("displayNameSingular", json!(s(cfg, "displayNameSingular")));
        self.set("displayNameGender", json!(if s(cfg, "displayNameGender") == "f" { "f" } else { "m" }));
        let import = sub("importConfig");
        self.set("featureImport", json!(!php_empty(import.get("enabled"))));
        self.set("featureImportMode", json!(if s(&import, "mode") == "upsert" { "upsert" } else { "create" }));
        self.set("featureImportKey", json!(s(&import, "key")));
        self.set("featureHistory", json!(sub("history").get("enabled") != Some(&Value::Bool(false))));
        let draft = sub("formDraft");
        let draft_on = match draft.get("enabled").filter(|v| !v.is_null()) {
            Some(v) => v == &Value::Bool(true),
            None => self.form_draft_default,
        };
        self.set("featureFormDraft", json!(draft_on));
        let conflicts = sub("conflictCheck");
        let conflicts_on = conflicts.get("enabled").filter(|v| !v.is_null()).map_or(self.conflict_default, |v| !php_empty(Some(v)));
        self.set("featureConflictCheck", json!(conflicts_on));
        let compare = sub("compare");
        let compare_on = compare.get("enabled").filter(|v| !v.is_null()).map_or(self.compare_default, |v| !php_empty(Some(v)));
        self.set("featureCompare", json!(compare_on));
        self.set("featureAttachments", json!(sub("attachments").get("enabled") != Some(&Value::Bool(false))));
        self.set("kanbanField", json!(s(&sub("kanbanConfig"), "field")));
        let calendar = sub("calendarConfig");
        self.set("calendarStart", json!(s(&calendar, "start")));
        self.set("calendarEnd", json!(s(&calendar, "end")));
        self.set("configLinkLinha", json!(s(cfg, "configLinkLinha")));
        self.set("urlFiltersTitle", json!(cfg.get("urlFiltersTitle").and_then(Value::as_str).unwrap_or_default()));
        self.set("tabsText", json!(listing_tabs::to_text(cfg.get("tabs"))));
        self.set("chartsText", json!(listing_charts::to_text(cfg.get("charts"))));
        self.set("tableClass", json!(s(cfg, "tableClass")));
        self.set("theadClass", json!(s(cfg, "theadClass")));

        let cache = sub("cacheStrategy");
        self.set("cacheEnabled", json!(cache.get("enabled").filter(|v| !v.is_null()).is_none_or(php_truthy)));
        self.set("cacheTtl", json!(cache.get("ttl").filter(|v| !v.is_null()).map_or(300, int_of)));
        let export = sub("exportConfig");
        self.set("exportAsyncThreshold", json!(export.get("asyncThreshold").filter(|v| !v.is_null()).map_or(1000, int_of)));
        self.set("exportMaxRows", json!(export.get("maxRows").filter(|v| !v.is_null()).map_or(10000, int_of)));
        self.set("exportOrientation", json!(export.get("orientation").filter(|v| !v.is_null()).map_or_else(|| "landscape".to_owned(), scalar_text)));
        let ui = sub("uiPreferences");
        self.set("uiCompactMode", json!(ui.get("compactMode").is_some_and(php_truthy)));
        self.set("uiStickyHeader", json!(ui.get("stickyHeader").filter(|v| !v.is_null()).is_none_or(php_truthy)));
        self.set("uiCopyCell", json!(ui.get("copyCell").filter(|v| !v.is_null()).is_none_or(php_truthy)));

        let bc = sub("broadcast");
        self.set("broadcastEnabled", json!(bc.get("enabled").is_some_and(php_truthy)));
        self.set("broadcastChannel", json!(s(&bc, "channel")));
        self.set("broadcastEvent", json!(s(&bc, "event")));
        // Quem liga agora comeca no privado; quem ja tinha ligado mantem o que tinha.
        self.set("broadcastType", json!(if !php_empty(bc.get("enabled")) { crate::realtime::kind(&bc) } else { "private".to_owned() }));
        self.set("broadcastPerCompany", json!(!php_empty(bc.get("perCompany"))));

        self.set("groupBy", json!(s(cfg, "groupBy")));
        self.set("groupBreak", json!(s(cfg, "groupBreak")));
        let period = s(cfg, "groupBreakPeriod");
        self.set("groupBreakPeriod", json!(if ["day", "month", "year"].contains(&period.as_str()) { period } else { String::new() }));

        let detail = as_list(cfg.get("masterDetail")).first().map(obj).unwrap_or_default();
        self.set("detailModel", json!(s(&detail, "model")));
        self.set("detailForeignKey", json!(s(&detail, "foreignKey")));
        self.set("detailTitle", json!(s(&detail, "title")));

        let hooks = sub("lifecycleHooks");
        for (name, key) in [
            ("hookBeforeCreate", "beforeCreate"),
            ("hookAfterCreate", "afterCreate"),
            ("hookBeforeUpdate", "beforeUpdate"),
            ("hookAfterUpdate", "afterUpdate"),
            ("hookBeforeDelete", "beforeDelete"),
            ("hookAfterDelete", "afterDelete"),
        ] {
            self.set(name, json!(hook_text(hooks.get(key))));
        }

        let perms = sub("permissions");
        self.set("permissionCreate", json!(s(&perms, "create")));
        self.set("permissionEdit", json!(s(&perms, "edit")));
        self.set("permissionDelete", json!(s(&perms, "delete")));
        self.set("permissionExport", json!(s(&perms, "export")));
        self.set("permissionRestore", json!(s(&perms, "restore")));
        for (name, key) in [("showCreateButton", "showCreateButton"), ("showEditButton", "showEditButton"), ("showDeleteButton", "showDeleteButton"), ("showTrashButton", "showTrashButton")] {
            self.set(name, json!(perms.get(key).filter(|v| !v.is_null()).is_none_or(php_truthy)));
        }
        let identifier = perms
            .get("permissionIdentifier")
            .filter(|v| !v.is_null())
            .or_else(|| perms.get("identifier").filter(|v| !v.is_null()))
            .map_or_else(|| self.default_identifier(), scalar_text);
        self.set("permissionIdentifier", json!(identifier));
    }

    // ── O documento ─────────────────────────────────────────────────────────

    fn list(&self, key: &str) -> &Vec<Value> {
        match key {
            "columns" => &self.fields,
            "customFilters" => &self.filters,
            "conditionStyles" => &self.styles,
            "joins" => &self.joins,
            _ => &self.rules,
        }
    }

    fn list_mut(&mut self, key: &str) -> &mut Vec<Value> {
        match key {
            "columns" => &mut self.fields,
            "customFilters" => &mut self.filters,
            "conditionStyles" => &mut self.styles,
            "joins" => &mut self.joins,
            _ => &mut self.rules,
        }
    }

    /// O estado que o cliente edita: as listas e as configuracoes.
    pub(crate) fn document(&self) -> Value {
        let mut doc = Map::new();
        for key in LISTS {
            doc.insert(key.into(), Value::Array(self.list(key).iter().map(object).collect()));
        }
        let mut settings = Map::new();
        for (name, _) in settings_list() {
            settings.insert((*name).to_owned(), self.settings.get(*name).cloned().unwrap_or(Value::Null));
        }
        doc.insert("settings".into(), Value::Object(settings));
        Value::Object(doc)
    }

    /// `applyDocument` (os valores ja validados por `check_document`): uma chave ausente fica.
    pub(crate) fn apply(&mut self, document: &Map<String, Value>) {
        for key in LISTS {
            if let Some(Value::Array(items)) = document.get(key) {
                *self.list_mut(key) = items.clone();
            }
        }
        let Some(Value::Object(settings)) = document.get("settings") else { return };
        for (name, kind) in settings_list() {
            let Some(value) = settings.get(*name) else { continue };
            let cast = match kind {
                Kind::Bool => json!(filter_bool(value)),
                Kind::Int => json!(int_of(value)),
                Kind::Str => json!(match value {
                    Value::Null => String::new(),
                    other => scalar_text(other),
                }),
            };
            self.settings.insert((*name).to_owned(), cast);
        }
    }

    /// As listas, o subformulario e o indice: mudou alguma coisa?
    fn fingerprint(&self, section: Section) -> String {
        let mut state = vec![Value::Object(self.forms[slot(section)].clone()), if section.has_editing() { json!(self.editing[slot(section)]) } else { Value::Null }];
        for key in LISTS {
            state.push(Value::Array(self.list(key).clone()));
        }
        Value::Array(state).to_string()
    }

    /// Os placeholders das notificacoes e o aviso do trait (no Rust as regras nao dependem dele).
    pub(crate) fn hints(&self) -> Value {
        json!({ "placeholders": self.placeholders(), "traitMissing": false })
    }

    /// `notificationPlaceholderOptions`.
    fn placeholders(&self) -> Vec<String> {
        let mut columns: Vec<String> = Vec::new();
        for field in &self.fields {
            let f = obj(field);
            let name = s(&f, "colsNomeFisico");
            if name.is_empty() || s(&f, "colsTipo") == "action" || !php_empty(f.get("colsPermission")) {
                continue;
            }
            if !columns.contains(&name) {
                columns.push(name);
            }
        }
        if self.has_id {
            let restricted = self.fields.iter().any(|f| f.get("colsNomeFisico").map(scalar_text).as_deref() == Some("id") && !php_empty(f.get("colsPermission")));
            if !restricted && !columns.iter().any(|c| c == "id") {
                columns.push("id".into());
            }
        }
        columns
    }

    // ── As acoes ────────────────────────────────────────────────────────────

    pub(crate) fn run(&mut self, action: &str, index: i64, order: &[i64]) {
        let idx = usize::try_from(index).ok();
        match action {
            "addField" => self.add_field(),
            "editField" => {
                if let Some(i) = idx.filter(|i| *i < self.fields.len()) {
                    self.editing[slot(Section::Field)] = index;
                    self.forms[slot(Section::Field)] = obj(&self.fields[i]);
                }
            }
            "updateField" => {
                let e = self.editing[slot(Section::Field)];
                if let Some(i) = usize::try_from(e).ok().filter(|i| *i < self.fields.len()) {
                    let form = self.forms[slot(Section::Field)].clone();
                    self.fields[i] = Value::Object(self.resolve_join_defaults(form));
                    self.forms[slot(Section::Field)] = Map::new();
                    self.editing[slot(Section::Field)] = -1;
                }
            }
            "cancelEditField" => {
                self.forms[slot(Section::Field)] = Map::new();
                self.editing[slot(Section::Field)] = -1;
            }
            "removeField" => splice(&mut self.fields, idx),
            "moveFieldUp" => {
                if let Some(i) = idx.filter(|i| *i > 0 && *i < self.fields.len()) {
                    self.fields.swap(i - 1, i);
                }
            }
            "moveFieldDown" => {
                if let Some(i) = idx.filter(|i| self.fields.len() > 1 && *i < self.fields.len() - 1) {
                    self.fields.swap(i, i + 1);
                }
            }
            "reorderFields" => self.reorder(order),
            "addAction" => self.add_action(),
            "editAction" => {
                if let Some(i) = idx.filter(|i| *i < self.fields.len() && s(&obj(&self.fields[*i]), "colsTipo") == "action") {
                    self.forms[slot(Section::Action)] = obj(&self.fields[i]);
                    self.editing[slot(Section::Action)] = index;
                }
            }
            "cancelEditAction" => {
                self.forms[slot(Section::Action)] = Map::new();
                self.editing[slot(Section::Action)] = -1;
            }
            "removeAction" => {
                splice(&mut self.fields, idx);
                if self.editing[slot(Section::Action)] == index {
                    self.forms[slot(Section::Action)] = Map::new();
                    self.editing[slot(Section::Action)] = -1;
                }
            }
            "addJoin" => self.add_join(),
            "editJoin" => {
                if let Some(i) = idx.filter(|i| *i < self.joins.len()) {
                    let join = obj(&self.joins[i]);
                    let lines: Vec<String> = as_list(join.get("select")).iter().map(|sel| format!("{}:{}", s(&obj(sel), "column"), s(&obj(sel), "alias"))).collect();
                    self.editing[slot(Section::Join)] = index;
                    let mut form = Map::new();
                    form.insert("type".into(), join.get("type").filter(|v| !v.is_null()).cloned().unwrap_or(json!("left")));
                    form.insert("table".into(), join.get("table").filter(|v| !v.is_null()).cloned().unwrap_or(json!("")));
                    form.insert("first".into(), join.get("first").filter(|v| !v.is_null()).cloned().unwrap_or(json!("")));
                    form.insert("second".into(), join.get("second").filter(|v| !v.is_null()).cloned().unwrap_or(json!("")));
                    form.insert("distinct".into(), join.get("distinct").filter(|v| !v.is_null()).cloned().unwrap_or(json!(false)));
                    form.insert("selectRaw".into(), json!(lines.join("\n")));
                    self.forms[slot(Section::Join)] = form;
                }
            }
            "cancelEditJoin" => {
                self.forms[slot(Section::Join)] = Map::new();
                self.editing[slot(Section::Join)] = -1;
            }
            "removeJoin" => {
                splice(&mut self.joins, idx);
                if self.editing[slot(Section::Join)] == index {
                    self.forms[slot(Section::Join)] = Map::new();
                    self.editing[slot(Section::Join)] = -1;
                }
            }
            "addNotificationRule" => self.add_rule(),
            "editNotificationRule" => {
                if let Some(i) = idx.filter(|i| *i < self.rules.len()) {
                    self.editing[slot(Section::Notification)] = index;
                    self.forms[slot(Section::Notification)] = obj(&self.rules[i]);
                }
            }
            "cancelEditNotificationRule" => {
                self.forms[slot(Section::Notification)] = Map::new();
                self.editing[slot(Section::Notification)] = -1;
            }
            "removeNotificationRule" => {
                splice(&mut self.rules, idx);
                if self.editing[slot(Section::Notification)] == index {
                    self.forms[slot(Section::Notification)] = Map::new();
                    self.editing[slot(Section::Notification)] = -1;
                }
            }
            "addCustomFilter" => {
                let form = self.forms[slot(Section::Filter)].clone();
                if !php_empty(form.get("field")) {
                    self.filters.push(Value::Object(form));
                    self.forms[slot(Section::Filter)] = Map::new();
                }
            }
            "removeCustomFilter" => splice(&mut self.filters, idx),
            "addConditionStyle" => {
                let form = self.forms[slot(Section::Style)].clone();
                if !php_empty(form.get("field")) {
                    self.styles.push(Value::Object(form));
                    self.forms[slot(Section::Style)] = Map::new();
                }
            }
            "removeConditionStyle" => splice(&mut self.styles, idx),
            _ => {}
        }
    }

    fn add_field(&mut self) {
        let form = self.forms[slot(Section::Field)].clone();
        if php_empty(form.get("colsNomeFisico")) {
            return;
        }
        let defaults = json!({
            "colsTipo": "text", "colsGravar": true, "colsRequired": false, "colsAlign": "text-start",
            "colsIsFilterable": true, "colsFilterMultiple": false,
            "colsNomeLogico": crate::php::ucfirst(&s(&form, "colsNomeFisico")),
            "colsRenderer": "", "colsRendererBadges": [], "colsRendererCurrency": "BRL", "colsRendererCents": false,
            "colsRendererDecimals": 2, "colsRendererMaxChars": 50, "colsRendererLinkTemplate": "", "colsRendererLinkLabel": "",
            "colsRendererLinkNewTab": false, "colsRendererBoolTrue": crate::lang::t("bool_yes"), "colsRendererBoolFalse": crate::lang::t("bool_no"), "colsRendererImageWidth": 40,
            "colsMask": "", "colsMaskTransform": "", "colsRelacaoNested": "", "colsRelacaoLink": "", "colsRepeater": "", "colsPivotTable": "", "colsPivotForeign": "", "colsPivotRelated": "", "colsValidations": [],
            "colsSDTipo": "model", "colsSDInitWithData": true,
            "colsCellStyle": "", "colsCellClass": "", "colsCellIcon": "", "colsMinWidth": "",
        });
        let merged = merge(&obj(&defaults), &form);
        let merged = self.resolve_join_defaults(merged);
        self.fields.push(Value::Object(merged));
        self.forms[slot(Section::Field)] = Map::new();
    }

    /// `resolveJoinDefaults`: as tres regras das colunas que vem de um JOIN.
    fn resolve_join_defaults(&self, mut field: Map<String, Value>) -> Map<String, Value> {
        if self.joins.is_empty() {
            return field;
        }
        let mut nome = s(&field, "colsNomeFisico");
        let mut source = s(&field, "colsSource");
        let mut alias_map: Vec<(String, String, String)> = Vec::new(); // alias, table, column
        let mut qualified: Vec<(String, String)> = Vec::new(); // column, alias
        for join in &self.joins {
            let j = obj(join);
            for sel in as_list(j.get("select")) {
                let sel = obj(&sel);
                let alias = s(&sel, "alias").trim().to_owned();
                let column = s(&sel, "column").trim().to_owned();
                if !alias.is_empty() && alias != "0" && !column.is_empty() && column != "0" {
                    alias_map.retain(|(a, _, _)| *a != alias);
                    alias_map.push((alias.clone(), s(&j, "table"), column.clone()));
                    qualified.retain(|(c, _)| *c != column);
                    qualified.push((column, alias));
                }
            }
        }
        let tables: Vec<String> = self.joins.iter().map(|j| s(&obj(j), "table")).collect();
        let matches = |table: &str, rel: &str| table == rel || same_word_singular_or_plural(table, rel);

        // Regra 3: "a.b.coluna" (3+ partes).
        if !source.is_empty() && source.matches('.').count() >= 2 {
            let mut segments: Vec<&str> = source.split('.').collect();
            let last_col = segments.pop().unwrap_or_default().to_owned();
            let last_rel = segments.pop().unwrap_or_default().to_owned();
            if let Some(resolved) = tables.iter().find(|t| matches(t, &last_rel)) {
                let q = format!("{resolved}.{last_col}");
                field.insert("colsSource".into(), json!(q));
                field.insert("colsGravar".into(), json!(false));
                if let Some((_, alias)) = qualified.iter().find(|(c, _)| *c == q) {
                    field.insert("colsNomeFisico".into(), json!(alias));
                }
                source = q;
                nome = s(&field, "colsNomeFisico");
            }
        }
        // Regra 1: o nome e o alias de um select de JOIN.
        if let Some((_, _, column)) = alias_map.iter().find(|(a, _, _)| *a == nome) {
            field.insert("colsGravar".into(), json!(false));
            if source.is_empty() || !source.contains('.') {
                field.insert("colsSource".into(), json!(column));
            }
        }
        // Regra 2: "relacao.coluna" → "tabela.coluna".
        if !source.is_empty() && source.matches('.').count() == 1 {
            let (relation, column) = source.split_once('.').unwrap_or_default();
            for table in &tables {
                if table == relation {
                    break;
                }
                if same_word_singular_or_plural(table, relation) {
                    field.insert("colsSource".into(), json!(format!("{table}.{column}")));
                    field.insert("colsGravar".into(), json!(false));
                    break;
                }
            }
        }
        field
    }

    /// `reorderFields`: a ordem nova; as acoes ficam no lugar quando a ordem so nomeia colunas.
    fn reorder(&mut self, order: &[i64]) {
        let reordered: Vec<Value> = order.iter().filter_map(|i| usize::try_from(*i).ok().and_then(|i| self.fields.get(i)).cloned()).collect();
        if reordered.len() == self.fields.len() {
            self.fields = reordered;
            return;
        }
        let is_action = |f: &Value| f.get("colsTipo").and_then(Value::as_str) == Some("action");
        let columns = self.fields.iter().filter(|f| !is_action(f)).count();
        let dragged: Vec<Value> = reordered.iter().filter(|f| !is_action(f)).cloned().collect();
        let mut unique = order.to_vec();
        unique.sort_unstable();
        unique.dedup();
        if dragged.len() != columns || dragged.len() != reordered.len() || unique.len() != order.len() {
            return;
        }
        let mut next = dragged.into_iter();
        self.fields = self.fields.iter().map(|f| if is_action(f) { f.clone() } else { next.next().unwrap_or_else(|| f.clone()) }).collect();
    }

    fn add_action(&mut self) {
        let form = self.forms[slot(Section::Action)].clone();
        if php_empty(form.get("colsNomeLogico")) {
            return;
        }
        let data: Map<String, Value> = form.into_iter().filter(|(_, v)| !v.is_null() && v.as_str() != Some("")).collect();
        let base = obj(&json!({ "actionType": "link", "actionValue": "", "actionIcon": "bx bx-link", "actionColor": "primary", "actionPermission": "" }));
        let forced = obj(&json!({ "colsNomeFisico": "id", "colsTipo": "action", "colsGravar": false, "colsRequired": false, "colsIsFilterable": false }));
        let merged = Value::Object(merge(&merge(&base, &data), &forced));
        let e = self.editing[slot(Section::Action)];
        match usize::try_from(e).ok().filter(|i| *i < self.fields.len()) {
            Some(i) => self.fields[i] = merged,
            None => self.fields.push(merged),
        }
        self.forms[slot(Section::Action)] = Map::new();
        self.editing[slot(Section::Action)] = -1;
    }

    fn add_join(&mut self) {
        let form = self.forms[slot(Section::Join)].clone();
        let table = s(&form, "table").trim().to_owned();
        if table.is_empty() || table == "0" {
            return;
        }
        if self.editing[slot(Section::Join)] < 0 && self.joins.iter().any(|j| s(&obj(j), "table") == table) {
            self.join_error = Some(tr("cfg_join_exists", &[("table", &table)]));
            return;
        }
        let mut select = Vec::new();
        for line in s(&form, "selectRaw").split('\n') {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let (column, alias) = match line.split_once(':') {
                Some((c, a)) => (c.trim().to_owned(), a.trim().to_owned()),
                None => (line.to_owned(), line.replace('.', "_")),
            };
            if !column.is_empty() && column != "0" {
                select.push(json!({ "column": column, "alias": alias }));
            }
        }
        let entry = json!({
            "type": form.get("type").filter(|v| !v.is_null()).cloned().unwrap_or(json!("left")),
            "table": table,
            "first": s(&form, "first").trim(),
            "second": s(&form, "second").trim(),
            "distinct": form.get("distinct").is_some_and(php_truthy),
            "select": select,
        });
        let e = self.editing[slot(Section::Join)];
        match usize::try_from(e).ok().filter(|i| *i < self.joins.len()) {
            Some(i) => self.joins[i] = entry,
            None => self.joins.push(entry),
        }
        self.forms[slot(Section::Join)] = Map::new();
        self.editing[slot(Section::Join)] = -1;
    }

    fn add_rule(&mut self) {
        let form = self.forms[slot(Section::Notification)].clone();
        let event = s(&form, "event").trim().to_owned();
        let title = s(&form, "title").trim().to_owned();
        if event.is_empty() || event == "0" || title.is_empty() || title == "0" {
            return;
        }
        let entry = json!({
            "event": event,
            "audience": form.get("audience").filter(|v| !v.is_null()).cloned().unwrap_or(json!("user")),
            "audienceValue": s(&form, "audienceValue").trim(),
            "title": title,
            "body": s(&form, "body").trim(),
            "url": s(&form, "url").trim(),
            "type": form.get("type").filter(|v| !v.is_null()).cloned().unwrap_or(json!("info")),
            "category": s(&form, "category").trim(),
            "icon": s(&form, "icon").trim(),
            "actionLabel": s(&form, "actionLabel").trim(),
            "notifySelf": form.get("notifySelf").is_some_and(php_truthy),
        });
        let e = self.editing[slot(Section::Notification)];
        match usize::try_from(e).ok().filter(|i| *i < self.rules.len()) {
            Some(i) => self.rules[i] = entry,
            None => self.rules.push(entry),
        }
        self.forms[slot(Section::Notification)] = Map::new();
        self.editing[slot(Section::Notification)] = -1;
    }

    // ── A previa e a gravacao ───────────────────────────────────────────────

    /// `previewFormCols` + o que o controller manda de cada campo.
    pub(crate) fn preview(&self) -> Value {
        let mut labels: Map<String, Value> = Map::new();
        for column in &self.fields {
            let c = obj(column);
            if let Some(name) = c.get("colsNomeFisico").filter(|v| !v.is_null() && !v.is_array() && !v.is_object()) {
                let name = scalar_text(name);
                if !labels.contains_key(&name) {
                    let label = c.get("colsNomeLogico").filter(|v| !v.is_null()).map_or_else(|| name.clone(), scalar_text);
                    labels.insert(name, json!(label));
                }
            }
        }
        let gravar = |v: Option<&Value>| matches!(v, Some(Value::Bool(true))) || matches!(v, Some(Value::String(x)) if x == "S" || x == "1") || v.and_then(Value::as_i64) == Some(1) && v.is_some_and(Value::is_number);
        let mut fields = Vec::new();
        for column in &self.fields {
            let c = obj(column);
            if !gravar(c.get("colsGravar")) || s(&c, "colsTipo") == "action" {
                continue;
            }
            let field = s(&c, "colsNomeFisico");
            let scalar = |key: &str| c.get(key).filter(|v| !v.is_null() && !v.is_array() && !v.is_object()).map(scalar_text);
            let depends = scalar("colsSDDependsOn").filter(|d| !d.is_empty());
            let select = match c.get("colsSelect") {
                Some(Value::String(raw)) if s(&c, "colsTipo") == "select" => Some(Value::Object(parse_cols_select(raw))),
                other => other.cloned(),
            };
            let mut options = Vec::new();
            match select {
                Some(Value::Object(map)) => {
                    for (label, value) in map {
                        options.push(json!({ "label": label, "value": if value.is_array() || value.is_object() || value.is_null() { String::new() } else { scalar_text(&value) } }));
                    }
                }
                Some(Value::Array(list)) => {
                    for value in list {
                        let text = if value.is_array() || value.is_object() || value.is_null() { String::new() } else { scalar_text(&value) };
                        options.push(json!({ "label": text, "value": text }));
                    }
                }
                _ => {}
            }
            let required = gravar(c.get("colsRequired"));
            fields.push(json!({
                "field": field,
                "label": c.get("colsNomeLogico").filter(|v| !v.is_null()).map_or_else(|| field.clone(), scalar_text),
                "type": c.get("colsTipo").filter(|v| !v.is_null()).map_or_else(|| "text".to_owned(), scalar_text),
                "required": required,
                "help": scalar("colsHelpText"),
                "block": scalar("colsFormBlock").unwrap_or_default().trim(),
                "computed": !php_empty(c.get("colsOnChange")),
                "mask": scalar("colsMask").unwrap_or_default(),
                "options": options,
                "dependsOn": depends,
                "dependsOnLabel": depends.as_ref().map(|d| labels.get(d).cloned().unwrap_or_else(|| json!(d))),
                "placeholder": scalar("colsSDPlaceholder").filter(|p| !p.is_empty()),
                "lazy": c.get("colsSDInitWithData") == Some(&Value::Bool(false)),
            }));
        }
        json!({ "title": self.st("displayName"), "fields": fields })
    }

    /// `buildConfigArray($existing)`: o que o editor grava, por cima da config gravada.
    pub(crate) fn build(&self, existing: &Map<String, Value>) -> Value {
        let sub = |key: &str| existing.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
        let mut out = existing.clone();
        let mut put = |key: &str, value: Value| {
            out.insert(key.to_owned(), value);
        };
        put("displayName", json!(self.st("displayName")));
        let singular = self.st("displayNameSingular").trim().to_owned();
        put("displayNameSingular", if singular.is_empty() { Value::Null } else { json!(singular) });
        put("displayNameGender", json!(if self.st("displayNameGender") == "f" { "f" } else { "m" }));
        let key = self.st("featureImportKey");
        put(
            "importConfig",
            Value::Object(merge(
                &sub("importConfig"),
                &obj(&json!({ "enabled": self.flag("featureImport"), "mode": if self.st("featureImportMode") == "upsert" { "upsert" } else { "create" }, "key": if key.is_empty() { Value::Null } else { json!(key) } })),
            )),
        );
        put("history", json!({ "enabled": self.flag("featureHistory") }));
        let draft = sub("formDraft");
        let draft_value = if draft.contains_key("enabled") || self.flag("featureFormDraft") != self.form_draft_default {
            Value::Object(merge(&draft, &obj(&json!({ "enabled": self.flag("featureFormDraft") }))))
        } else if draft.is_empty() {
            Value::Null
        } else {
            Value::Object(draft)
        };
        put("formDraft", draft_value);
        let decided = sub("conflictCheck").contains_key("enabled") || self.flag("featureConflictCheck") != self.conflict_default;
        put("conflictCheck", if decided { json!({ "enabled": self.flag("featureConflictCheck") }) } else { Value::Null });
        let decided = sub("compare").contains_key("enabled") || self.flag("featureCompare") != self.compare_default;
        put("compare", if decided { json!({ "enabled": self.flag("featureCompare") }) } else { Value::Null });
        put("attachments", json!({ "enabled": self.flag("featureAttachments") }));
        let kanban = self.st("kanbanField");
        put("kanbanConfig", if kanban.is_empty() { Value::Null } else { Value::Object(merge(&sub("kanbanConfig"), &obj(&json!({ "field": kanban })))) });
        let (start, end) = (self.st("calendarStart"), self.st("calendarEnd"));
        put(
            "calendarConfig",
            if start.is_empty() { Value::Null } else { Value::Object(merge(&sub("calendarConfig"), &obj(&json!({ "start": start, "end": if end.is_empty() { Value::Null } else { json!(end) } })))) },
        );
        put("crud", existing.get("crud").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!(self.entity)));
        put("configLinkLinha", json!(self.st("configLinkLinha")));
        let title = self.st("urlFiltersTitle").trim().to_owned();
        put("urlFiltersTitle", if title.is_empty() { Value::Null } else { json!(title) });
        // Um texto em que ninguem mexeu mantem o que esta gravado.
        let tabs = self.st("tabsText").trim().to_owned();
        if tabs != listing_tabs::to_text(existing.get("tabs")).trim() {
            put("tabs", Value::Array(listing_tabs::from_text(&tabs)));
        }
        let charts = self.st("chartsText").trim().to_owned();
        if charts != listing_charts::to_text(existing.get("charts")).trim() {
            put("charts", Value::Array(listing_charts::from_text(&charts)));
        }
        put("tableClass", json!(self.st("tableClass")));
        put("theadClass", json!(self.st("theadClass")));
        put("cols", Value::Array(self.fields_for_db()));
        put("totalizadores", self.totalizadores(&sub("totalizadores")));
        put("customFilters", Value::Array(self.filters.clone()));
        put("contitionStyles", Value::Array(self.styles.clone()));
        put("joins", Value::Array(self.joins.clone()));
        let mut perms = sub("permissions");
        perms.remove("identifier");
        let identifier = self.st("permissionIdentifier");
        put(
            "permissions",
            Value::Object(merge(
                &perms,
                &obj(&json!({
                    "create": or_null(&self.st("permissionCreate")),
                    "edit": or_null(&self.st("permissionEdit")),
                    "delete": or_null(&self.st("permissionDelete")),
                    "export": or_null(&self.st("permissionExport")),
                    "restore": or_null(&self.st("permissionRestore")),
                    "showCreateButton": self.flag("showCreateButton"),
                    "showEditButton": self.flag("showEditButton"),
                    "showDeleteButton": self.flag("showDeleteButton"),
                    "showTrashButton": self.flag("showTrashButton"),
                    "permissionIdentifier": if identifier.is_empty() || identifier == "0" { self.default_identifier() } else { identifier },
                })),
            )),
        );
        let cache = sub("cacheStrategy");
        put("cacheStrategy", json!({ "enabled": self.flag("cacheEnabled"), "ttl": self.int("cacheTtl"), "tags": cache.get("tags").filter(|v| !v.is_null()).cloned().unwrap_or(json!([])) }));
        let export = sub("exportConfig");
        let async_export = merge(&obj(&json!({ "enabled": false, "excel": true, "pdf": false })), &export.get("asyncExport").and_then(Value::as_object).cloned().unwrap_or_default());
        put(
            "exportConfig",
            Value::Object(merge(
                &export,
                &obj(&json!({
                    "enabled": true, "asyncThreshold": self.int("exportAsyncThreshold"), "maxRows": self.int("exportMaxRows"),
                    "orientation": self.st("exportOrientation"), "formats": ["excel", "pdf"], "chunkSize": 500,
                    "notificationChannel": "database", "asyncExport": async_export,
                })),
            )),
        );
        let ui = sub("uiPreferences");
        let hover = ui.get("highlightOnHover").filter(|v| !v.is_null()).cloned().unwrap_or(json!(true));
        put(
            "uiPreferences",
            Value::Object(merge(&ui, &obj(&json!({ "compactMode": self.flag("uiCompactMode"), "stickyHeader": self.flag("uiStickyHeader"), "copyCell": self.flag("uiCopyCell"), "highlightOnHover": hover })))),
        );
        let kind = self.st("broadcastType");
        put(
            "broadcast",
            json!({
                "enabled": self.flag("broadcastEnabled"),
                "channel": or_null(&self.st("broadcastChannel")),
                "event": or_null(&self.st("broadcastEvent")),
                "type": if BROADCAST_TYPES.iter().any(|(k, _)| *k == kind) { kind } else { "public".to_owned() },
                "perCompany": self.flag("broadcastPerCompany"),
            }),
        );
        put("groupBy", or_null(&self.st("groupBy")));
        put("groupBreak", or_null(&self.st("groupBreak")));
        let period = self.st("groupBreakPeriod");
        put("groupBreakPeriod", if ["day", "month", "year"].contains(&period.as_str()) { json!(period) } else { Value::Null });
        let (dm, dfk, dt) = (self.st("detailModel"), self.st("detailForeignKey"), self.st("detailTitle"));
        let master = if dm.is_empty() || dm == "0" || dfk.is_empty() || dfk == "0" {
            Value::Null
        } else {
            let mut list = as_list(existing.get("masterDetail"));
            let first = json!({ "model": dm, "foreignKey": dfk, "title": or_null(&dt) });
            if list.is_empty() {
                list.push(first);
            } else {
                list[0] = first;
            }
            Value::Array(list)
        };
        put("masterDetail", master);
        put(
            "lifecycleHooks",
            json!({
                "beforeCreate": or_null(&self.st("hookBeforeCreate")),
                "afterCreate": or_null(&self.st("hookAfterCreate")),
                "beforeUpdate": or_null(&self.st("hookBeforeUpdate")),
                "afterUpdate": or_null(&self.st("hookAfterUpdate")),
                "beforeDelete": or_null(&self.st("hookBeforeDelete")),
                "afterDelete": or_null(&self.st("hookAfterDelete")),
            }),
        );
        put("notifications", json!({ "rules": self.rules }));
        Value::Object(out)
    }

    /// `buildTotalizadores`: o totalizador das colunas do editor, e os de fora dele mantidos.
    fn totalizadores(&self, existing: &Map<String, Value>) -> Value {
        let mut editor_fields: Vec<String> = Vec::new();
        let mut columns: Vec<Value> = Vec::new();
        for field in &self.fields {
            let f = obj(field);
            let name = s(&f, "colsNomeFisico");
            if name.is_empty() {
                continue;
            }
            editor_fields.push(name.clone());
            if !php_empty(f.get("totalizadorEnabled")) {
                let aggregate = f.get("totalizadorType").filter(|v| !v.is_null()).map_or_else(|| "sum".to_owned(), scalar_text).to_lowercase();
                columns.push(json!({ "field": name, "aggregate": aggregate }));
            }
        }
        for tot in as_list(existing.get("columns")) {
            if let Some(o) = tot.as_object()
                && !php_empty(o.get("field"))
                && !editor_fields.contains(&s(o, "field"))
            {
                columns.push(tot.clone());
            }
        }
        let enabled = !columns.is_empty();
        Value::Object(merge(existing, &obj(&json!({ "enabled": enabled, "columns": columns }))))
    }

    /// `formatFieldsForDb`.
    fn fields_for_db(&self) -> Vec<Value> {
        self.fields
            .iter()
            .map(|field| {
                let Some(f) = field.as_object() else { return field.clone() };
                let mut f = f.clone();
                for key in ["totalizadorEnabled", "totalizadorType", "totalizadorFormat", "totalizadorLabel"] {
                    f.remove(key);
                }
                if let Some(Value::String(raw)) = f.get("colsSelect").cloned()
                    && s(&f, "colsTipo") == "select"
                {
                    let map = parse_cols_select(&raw);
                    // O jsonb do PostgreSQL reordena as chaves: a ordem escolhida vai junto (o Rust le).
                    let order: Vec<Value> = map.values().cloned().collect();
                    f.insert("colsSelect".into(), Value::Object(map));
                    f.insert("colsSelectOrder".into(), Value::Array(order));
                }
                if matches!(f.get("colsPermission"), Some(Value::String(p)) if p.trim().is_empty()) {
                    f.remove("colsPermission");
                }
                if matches!(s(&f, "colsTipo").as_str(), "searchdropdown" | "manytomany") {
                    f = normalize_sd(f);
                }
                Value::Object(f)
            })
            .collect()
    }
}

/// `normalizeSdField`: as chaves legadas do searchdropdown nas canonicas.
/// `sameWordSingularOrPlural` (PHP 1.67.3): a tabela e a relacao sao a mesma palavra, uma no
/// singular e a outra no plural — as regras antigas ("s" no fim) mais as do Laravel, que cobrem
/// `category` ↔ `categories` e `address` ↔ `addresses`.
fn same_word_singular_or_plural(table: &str, relation: &str) -> bool {
    table == format!("{relation}s")
        || table.trim_end_matches('s') == relation
        || table == crate::relations::plural(relation)
        || crate::relations::singular(table) == relation
}

fn normalize_sd(mut f: Map<String, Value>) -> Map<String, Value> {
    if php_empty(f.get("colsSDTipo")) && matches!(f.get("colsSDMode").and_then(Value::as_str), Some("model" | "service")) {
        let mode = f["colsSDMode"].clone();
        f.insert("colsSDTipo".into(), mode);
    }
    for (canonical, legacy) in [("colsSDValor", "colsSDValueField"), ("colsSDLabel", "colsSDLabelField"), ("colsSDOrder", "colsSDOrderBy")] {
        if php_empty(f.get(canonical)) && !php_empty(f.get(legacy)) {
            let v = f[legacy].clone();
            f.insert(canonical.into(), v);
        }
    }
    if s(&f, "colsSDTipo") == "service" && !php_empty(f.get("colsSDService")) && !php_empty(f.get("colsSDServiceMethod")) {
        let model = format!("{}\\{}", s(&f, "colsSDService").trim_end_matches(['\\', '/']), s(&f, "colsSDServiceMethod"));
        f.insert("colsSDModel".into(), json!(model));
    }
    f
}

/// `array_splice($list, $i, 1)`.
fn splice(list: &mut Vec<Value>, index: Option<usize>) {
    if let Some(i) = index.filter(|i| *i < list.len()) {
        list.remove(i);
    }
}

/// Um item de lista como objeto JSON, mesmo vazio.
fn object(value: &Value) -> Value {
    match value {
        Value::Array(a) if a.is_empty() => Value::Object(Map::new()),
        other => other.clone(),
    }
}

/// `(int) $value`.
fn int_of(value: &Value) -> i64 {
    match value {
        Value::Number(n) => n.as_i64().unwrap_or_else(|| n.as_f64().map_or(0, |f| f as i64)),
        Value::String(s) => crate::php::float(s) as i64,
        Value::Bool(true) => 1,
        _ => 0,
    }
}

/// `filter_var($value, FILTER_VALIDATE_BOOLEAN)`.
fn filter_bool(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() == Some(1.0),
        Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes"),
        _ => false,
    }
}

// ── A validacao do pedido (o Validator do controller) ────────────────────────

/// O nome do campo como o validador do Laravel o mostra (`document.settings.cache ttl`).
fn attribute(path: &str) -> String {
    crate::relations::to_snake(path).replace('_', " ")
}

fn is_laravel_bool(v: &Value) -> bool {
    matches!(v, Value::Bool(_)) || v.as_i64().is_some_and(|n| n == 0 || n == 1) || matches!(v.as_str(), Some("0" | "1"))
}

fn is_laravel_int(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.fract() == 0.0),
        Value::String(s) => {
            let t = s.strip_prefix(['-', '+']).unwrap_or(s);
            !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())
        }
        _ => false,
    }
}

/// Os erros do documento (`applyDocument`), no formato do validador.
fn check_document(document: &Value) -> Vec<(String, String)> {
    let mut errors = Vec::new();
    let Some(doc) = document.as_object() else {
        if !document.is_array() {
            errors.push(("document".into(), tr("v_array", &[("attribute", "document")])));
        }
        return errors;
    };
    if let Some(settings) = doc.get("settings")
        && !settings.is_object()
        && !matches!(settings, Value::Array(a) if a.is_empty())
    {
        errors.push(("document.settings".into(), tr("v_array", &[("attribute", &attribute("document.settings"))])));
    }
    for key in LISTS {
        let Some(list) = doc.get(key) else { continue };
        let path = format!("document.{key}");
        match list {
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    if !item.is_object() && !item.is_array() {
                        let p = format!("{path}.{i}");
                        errors.push((p.clone(), tr("v_array", &[("attribute", &attribute(&p))])));
                    }
                }
            }
            _ => errors.push((path.clone(), tr(if list.is_object() { "v_list" } else { "v_array" }, &[("attribute", &attribute(&path))]))),
        }
    }
    if let Some(Value::Object(settings)) = doc.get("settings") {
        for (name, kind) in settings_list() {
            let Some(value) = settings.get(*name) else { continue };
            let path = format!("document.settings.{name}");
            let bad = match kind {
                Kind::Bool => (!is_laravel_bool(value)).then_some("v_boolean"),
                Kind::Int => (!is_laravel_int(value)).then_some("v_integer"),
                Kind::Str => (!value.is_null() && !value.is_string()).then_some("v_string"),
            };
            if let Some(key) = bad {
                errors.push((path.clone(), tr(key, &[("attribute", &attribute(&path))])));
            }
        }
    }
    errors
}

/// Os erros de `form`/`editing`/`index`/`order` de uma acao.
fn check_action(body: &Map<String, Value>, arg: Arg) -> Vec<(String, String)> {
    let mut errors = Vec::new();
    if let Some(form) = body.get("form")
        && !form.is_null()
        && !form.is_object()
        && !form.is_array()
    {
        errors.push(("form".into(), tr("v_array", &[("attribute", "form")])));
    }
    if let Some(editing) = body.get("editing").filter(|v| !v.is_null()) {
        if !is_laravel_int(editing) {
            errors.push(("editing".into(), tr("v_integer", &[("attribute", "editing")])));
        } else if int_of(editing) < -1 {
            errors.push(("editing".into(), tr("v_min_number", &[("attribute", "editing"), ("n", "-1")])));
        }
    }
    match arg {
        Arg::Index => match body.get("index").filter(|v| !v.is_null() && v.as_str() != Some("")) {
            None => errors.push(("index".into(), tr("v_required", &[("attribute", "index")]))),
            Some(v) if !is_laravel_int(v) => errors.push(("index".into(), tr("v_integer", &[("attribute", "index")]))),
            Some(v) if int_of(v) < 0 => errors.push(("index".into(), tr("v_min_number", &[("attribute", "index"), ("n", "0")]))),
            _ => {}
        },
        Arg::Order => match body.get("order") {
            None | Some(Value::Null) => errors.push(("order".into(), tr("v_required", &[("attribute", "order")]))),
            Some(Value::Array(items)) => {
                if items.is_empty() {
                    errors.push(("order".into(), tr("v_required", &[("attribute", "order")])));
                }
                for (i, item) in items.iter().enumerate() {
                    let p = format!("order.{i}");
                    if !is_laravel_int(item) {
                        errors.push((p.clone(), tr("v_integer", &[("attribute", &p)])));
                    } else if int_of(item) < 0 {
                        errors.push((p.clone(), tr("v_min_number", &[("attribute", &p), ("n", "0")])));
                    }
                }
            }
            Some(Value::Object(_)) => errors.push(("order".into(), tr("v_list", &[("attribute", "order")]))),
            Some(_) => errors.push(("order".into(), tr("v_array", &[("attribute", "order")]))),
        },
        Arg::None => {}
    }
    errors
}

// ── As rotas ─────────────────────────────────────────────────────────────────

fn denied() -> Response {
    (StatusCode::FORBIDDEN, Json(json!({ "message": t("permission_denied") }))).into_response()
}

/// A tela (o gate e a leitura primeiro), ou a recusa (404/403).
async fn screen_of(key: &str, request: &Request) -> laravel::Result<Result<Screen, Response>> {
    let Some(screen) = screens::resolve(key, request).await? else {
        return Ok(Err((StatusCode::NOT_FOUND, Json(json!({ "message": "Not Found" }))).into_response()));
    };
    if !gate::can(&screen, request, Action::Read).await? {
        return Ok(Err(denied()));
    }
    Ok(Ok(screen))
}

/// A tela e o editor aberto (`open`): o gate do editor e o `openModal`.
async fn open(key: &str, request: &Request) -> laravel::Result<Result<(Screen, Editor), Response>> {
    let screen = match screen_of(key, request).await? {
        Ok(screen) => screen,
        Err(refused) => return Ok(Err(refused)),
    };
    if !crate::permission::can_manage_config(request).await? {
        return Ok(Err(denied()));
    }
    Ok(Ok((screen.clone(), editor_for(&screen).await?)))
}

async fn editor_for(screen: &Screen) -> laravel::Result<Editor> {
    let has_id = crate::catalog::Catalog::default().has_column(&screen.table, "id").await?;
    // O modelo e a rota da config sao os da tela, nunca do cliente (o `open` do PHP).
    let route = screen.route();
    let mut editor = Editor::new(&screen.table, &route, crate::settings::current().form_draft, has_id);
    editor.conflict_default = crate::settings::current().conflict_check;
    editor.compare_default = crate::settings::current().compare;
    let stored = crud_store::find(&screen.table, &route).await?;
    editor.load(stored.as_ref().map(|row| &row.config).or(screen.defaults.as_ref()));
    Ok(editor)
}

/// `GET {tela}/config/can`: a engrenagem aparece para esta pessoa?
pub async fn can(Params(key): Params<String>, request: Request) -> laravel::Result<Json<Value>> {
    if screen_of(&key, &request).await?.is_err() {
        return Ok(Json(json!({ "can": false })));
    }
    Ok(Json(json!({ "can": crate::permission::can_manage_config(&request).await? })))
}

/// `GET {tela}/config`: o documento, as escolhas e o que o editor precisa para desenhar.
pub async fn show(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let (screen, editor) = match open(&key, &request).await? {
        Ok(found) => found,
        Err(refused) => return Ok(refused),
    };
    let modules = crate::modules::current();
    let company = crate::company::current(&request).await?.unwrap_or(0).max(1);
    let model_name = crate::config_cli::model_from_table(&screen.table);
    let model_base = if editor.entity.is_empty() { model_name } else { editor.entity.rsplit(['\\', '/']).next().unwrap_or_default().to_owned() };
    let kebab = crate::relations::to_snake(&model_base).replace('_', "-");
    Ok(Json(json!({
        "can": true,
        "screen": key,
        "model": screen.table,
        "route": editor.route,
        "document": editor.document(),
        "choices": choices(),
        "options": {
            "permissionsModule": modules.permissions,
            "permissionKeys": permission_keys().await?,
            "notificationsEnabled": crate::notification::current().enabled,
            "broadcast": {
                "base": model_base,
                "defaultChannel": format!("page-{kebab}-observer"),
                "defaultEvent": format!(".page{model_base}Observer"),
                "companyId": company,
                "prefixes": BROADCAST_TYPES.iter().map(|(k, v)| ((*k).to_owned(), json!(v))).collect::<Map<String, Value>>(),
            },
        },
        "hints": editor.hints(),
    }))
    .into_response())
}

/// `POST {tela}/config/actions/{acao}`: um botao do editor.
pub async fn action(Params((key, name)): Params<(String, String)>, request: Request) -> laravel::Result<Response> {
    let Some((_, section, arg)) = ACTIONS.iter().find(|(n, _, _)| *n == name).copied() else {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "message": "Not Found" }))).into_response());
    };
    let body = crate::admin::body(&request);
    let errors = check_action(&body, arg);
    if !errors.is_empty() {
        return Ok(crate::admin::invalid(&errors));
    }
    let (_, mut editor) = match open(&key, &request).await? {
        Ok(found) => found,
        Err(refused) => return Ok(refused),
    };
    if let Some(document) = body.get("document").filter(|d| !d.is_null()) {
        let errors = check_document(document);
        if !errors.is_empty() {
            return Ok(crate::admin::invalid(&errors));
        }
        editor.apply(&obj(document));
    }
    editor.forms[slot(section)] = body.get("form").map(obj).unwrap_or_default();
    if section.has_editing() {
        editor.editing[slot(section)] = body.get("editing").filter(|v| !v.is_null()).map_or(-1, int_of);
    }
    let before = editor.fingerprint(section);
    let index = body.get("index").map_or(0, int_of);
    let order: Vec<i64> = body.get("order").and_then(Value::as_array).map(|o| o.iter().map(int_of).collect()).unwrap_or_default();
    editor.run(name.as_str(), index, &order);
    if let Some(error) = editor.join_error.take() {
        return Ok(crate::admin::invalid(&[("table".into(), error)]));
    }
    let applied = before != editor.fingerprint(section);
    Ok(Json(json!({
        "document": editor.document(),
        "form": Value::Object(editor.forms[slot(section)].clone()),
        "editing": if section.has_editing() { editor.editing[slot(section)] } else { -1 },
        "applied": applied,
        "hints": editor.hints(),
    }))
    .into_response())
}

/// `POST {tela}/config/preview`: a previa inerte do formulario, do documento em edicao.
pub async fn preview(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let (_, mut editor) = match open(&key, &request).await? {
        Ok(found) => found,
        Err(refused) => return Ok(refused),
    };
    let body = crate::admin::body(&request);
    if let Some(document) = body.get("document").filter(|d| !d.is_null()) {
        let errors = check_document(document);
        if !errors.is_empty() {
            return Ok(crate::admin::invalid(&errors));
        }
        editor.apply(&obj(document));
    }
    Ok(Json(editor.preview()).into_response())
}

/// `POST {tela}/config/audience-count`: quantos receberiam a regra em edicao (estimativa).
pub async fn audience_count(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let body = crate::admin::body(&request);
    if let Some(form) = body.get("form")
        && !form.is_null()
        && !form.is_object()
        && !form.is_array()
    {
        return Ok(crate::admin::invalid(&[("form".into(), tr("v_array", &[("attribute", "form")]))]));
    }
    if let Err(refused) = open(&key, &request).await? {
        return Ok(refused);
    }
    let form = body.get("form").map(obj).unwrap_or_default();
    let audience = s(&form, "audience");
    let value = s(&form, "audienceValue").trim().to_owned();
    let count = match audience.as_str() {
        "user" => i64::from(!value.is_empty()),
        "role" if value.is_empty() => 0,
        "role" => role_users(Some(&value)).await,
        "staff" => role_users(None).await,
        _ => 0,
    };
    Ok(Json(json!({ "count": count })).into_response())
}

/// Os usuarios distintos com um papel ativo (de um nome, sem caixa e sem espacos nas pontas).
async fn role_users(role: Option<&str>) -> i64 {
    count_role_users(role).await.unwrap_or(0)
}

async fn count_role_users(role: Option<&str>) -> laravel::Result<i64> {
    {
        let mut catalog = crate::catalog::Catalog::default();
        if !catalog.has_table("ptah_user_roles").await? || !catalog.has_table("ptah_roles").await? {
            return Ok(0);
        }
        let rows = match role {
            Some(name) => {
                let name = name.trim().to_lowercase();
                laravel::db::query!(
                    "SELECT COUNT(DISTINCT ur.user_id) AS n FROM ptah_user_roles ur JOIN ptah_roles r ON r.id = ur.role_id WHERE ur.is_active = true AND ur.deleted_at IS NULL AND r.is_active = true AND r.deleted_at IS NULL AND LOWER(TRIM(r.name)) = {name}"
                )
                .select_as::<i64>()
                .await?
            }
            None => laravel::db::query!(
                "SELECT COUNT(DISTINCT ur.user_id) AS n FROM ptah_user_roles ur JOIN ptah_roles r ON r.id = ur.role_id WHERE ur.is_active = true AND ur.deleted_at IS NULL AND r.is_active = true AND r.deleted_at IS NULL"
            )
            .select_as::<i64>()
            .await?,
        };
        Ok(rows.first().copied().unwrap_or(0))
    }
}

/// `availablePermissionKeys`: os objetos ativos de paginas ativas; uma chave repetida em mais de
/// uma pagina vai qualificada (`pagina::obj_key`).
async fn permission_keys() -> laravel::Result<Vec<Value>> {
    if !crate::modules::current().permissions {
        return Ok(Vec::new());
    }
    let mut catalog = crate::catalog::Catalog::default();
    if !catalog.has_table("ptah_page_objects").await? {
        return Ok(Vec::new());
    }
    let rows = laravel::db::query!(
        "SELECT o.obj_key, o.obj_label, p.slug FROM ptah_page_objects o JOIN ptah_pages p ON p.id = o.page_id WHERE o.is_active = true AND p.is_active = true ORDER BY o.obj_key"
    )
    .select_as::<crate::row::JsonRow>()
    .await?;
    let rows: Vec<Map<String, Value>> = rows.into_iter().map(|crate::row::JsonRow(r)| r).collect();
    Ok(permission_options(&rows))
}

fn permission_options(rows: &[Map<String, Value>]) -> Vec<Value> {
    let mut slugs: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    for r in rows {
        let entry = slugs.entry(s(r, "obj_key")).or_default();
        let slug = s(r, "slug");
        if !slug.is_empty() && !entry.contains(&slug) {
            entry.push(slug);
        }
    }
    rows.iter()
        .map(|r| {
            let key = s(r, "obj_key");
            let slug = s(r, "slug");
            let colliding = slugs.get(&key).is_some_and(|list| list.len() > 1);
            let value = if colliding { format!("{slug}::{key}") } else { key.clone() };
            json!({ "value": value, "label": format!("{key} — {} ({slug})", s(r, "obj_label")) })
        })
        .collect()
}

/// `PUT {tela}/config`: grava (o merge com a config gravada, a validacao do esquema).
pub async fn update(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let body = crate::admin::body(&request);
    match body.get("document") {
        None | Some(Value::Null) => return Ok(crate::admin::invalid(&[("document".into(), tr("v_required", &[("attribute", "document")]))])),
        Some(d) if !d.is_object() && !d.is_array() => return Ok(crate::admin::invalid(&[("document".into(), tr("v_array", &[("attribute", "document")]))])),
        Some(Value::Array(a)) if a.is_empty() => return Ok(crate::admin::invalid(&[("document".into(), tr("v_required", &[("attribute", "document")]))])),
        _ => {}
    }
    let (screen, mut editor) = match open(&key, &request).await? {
        Ok(found) => found,
        Err(refused) => return Ok(refused),
    };
    let document = body.get("document").cloned().unwrap_or(Value::Null);
    let errors = check_document(&document);
    if !errors.is_empty() {
        return Ok(crate::admin::invalid(&errors));
    }
    editor.apply(&obj(&document));
    let route = screen.route();
    let existing = crud_store::find(&screen.table, &route).await?.map(|row| row.config).or_else(|| screen.defaults.clone()).map(|config| obj(&config)).unwrap_or_default();
    let config = editor.build(&existing);
    if let Err(e) = crud_store::save(&screen.table, &config, &route).await? {
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "message": e.message, "errors": { "config": [e.message] }, "path": e.path }))).into_response());
    }
    // O que ficou gravado, como a proxima abertura do editor leria.
    let fresh = editor_for(&screen).await?;
    Ok(Json(json!({
        "ok": true,
        "message": t("cfg_saved_success"),
        "event": "ptah:crud-config-updated",
        "document": fresh.document(),
        "hints": fresh.hints(),
    }))
    .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(config: Value) -> Editor {
        let mut e = Editor::new("products", "", false, true);
        e.load(Some(&config));
        e
    }

    #[test]
    fn carrega_a_config_no_estado_do_editor() {
        let e = editor(json!({
            "crud": "Product",
            "displayName": "Produtos",
            "cols": [
                {"colsNomeFisico": "status", "colsTipo": "select", "colsSelect": {"Ativo": "a", "Inativo": "i"}, "colsSelectOrder": ["i", "a"]},
                {"colsNomeFisico": "price", "totalizadorFormat": "x"},
            ],
            "totalizadores": {"enabled": true, "columns": [{"field": "price", "aggregate": "avg"}]},
            "permissions": {"identifier": "legado", "showTrashButton": false},
            "broadcast": {"enabled": false},
            "lifecycleHooks": {"beforeCreate": {"handler": "@X", "critical": true}},
            "formDraft": {"exclude": ["x"]},
        }));
        let doc = e.document();
        assert_eq!(doc["columns"][0]["colsSelect"], "Inativo;i;;Ativo;a", "a ordem do colsSelectOrder");
        assert!(doc["columns"][0].get("colsSelectOrder").is_none(), "a chave interna nao vai ao documento (o do PHP nao tem)");
        assert_eq!(doc["columns"][1]["totalizadorEnabled"], true);
        assert_eq!(doc["columns"][1]["totalizadorType"], "avg");
        assert!(doc["columns"][1].get("totalizadorFormat").is_none());
        assert_eq!(doc["columns"][0]["totalizadorEnabled"], false);
        let st = &doc["settings"];
        assert_eq!(st["displayName"], "Produtos");
        assert_eq!(st["permissionIdentifier"], "legado");
        assert_eq!(st["showTrashButton"], false);
        assert_eq!(st["showCreateButton"], true);
        assert_eq!(st["broadcastType"], "private", "quem liga agora comeca no privado");
        assert_eq!(st["hookBeforeCreate"], "@X");
        assert_eq!(st["featureFormDraft"], false);
        assert_eq!(st["cacheTtl"], 300);
        assert_eq!(st.as_object().unwrap().len(), 55);
        // Sem permissionIdentifier: page + o crud.
        let e = editor(json!({"crud": "Catalog/Product"}));
        assert_eq!(e.document()["settings"]["permissionIdentifier"], "pageProduct");
    }

    #[test]
    fn acoes_de_coluna() {
        let mut e = editor(json!({"cols": [{"colsNomeFisico": "a"}, {"colsNomeFisico": "id", "colsTipo": "action", "colsNomeLogico": "Ver"}, {"colsNomeFisico": "b"}]}));
        // addField sem nome nao faz nada.
        let before = e.fingerprint(Section::Field);
        e.run("addField", 0, &[]);
        assert_eq!(before, e.fingerprint(Section::Field));
        e.forms[0] = obj(&json!({"colsNomeFisico": "name", "colsTipo": "number"}));
        e.run("addField", 0, &[]);
        assert_eq!(e.fields.len(), 4);
        assert_eq!(e.fields[3]["colsNomeLogico"], "Name");
        assert_eq!(e.fields[3]["colsTipo"], "number", "o form vence o padrao");
        assert_eq!(e.fields[3]["colsRendererCurrency"], "BRL");
        assert!(e.forms[0].is_empty());
        e.run("moveFieldUp", 3, &[]);
        assert_eq!(e.fields[2]["colsNomeFisico"], "name");
        e.run("moveFieldDown", 3, &[]); // o ultimo nao desce
        assert_eq!(e.fields[3]["colsNomeFisico"], "b");
        // A ordem arrastada so nomeia as colunas: a acao fica no lugar.
        e.run("reorderFields", 0, &[3, 2, 0]);
        let names: Vec<String> = e.fields.iter().map(|f| scalar_text(&f["colsNomeFisico"])).collect();
        assert_eq!(names, ["b", "id", "name", "a"]);
        // Ordem invalida (repetida) nao muda nada.
        e.run("reorderFields", 0, &[0, 0, 2]);
        assert_eq!(e.fields[0]["colsNomeFisico"], "b");
        e.run("editField", 2, &[]);
        assert_eq!(e.editing[0], 2);
        e.forms[0].insert("colsNomeLogico".into(), json!("Bê"));
        e.run("updateField", 0, &[]);
        assert_eq!(e.fields[2]["colsNomeLogico"], "Bê");
        assert_eq!(e.editing[0], -1);
        e.run("removeField", 0, &[]);
        assert_eq!(e.fields.len(), 3);
    }

    #[test]
    fn plural_em_ies_e_es_casa_com_a_relacao() {
        for (table, rel) in [("categories", "category"), ("addresses", "address"), ("brands", "brand"), ("boxes", "box")] {
            assert!(same_word_singular_or_plural(table, rel), "{table} x {rel}");
        }
        assert!(!same_word_singular_or_plural("brands", "category"));
        // Regra 3 com -ies: "item.category.name" acha a tabela categories.
        let mut e = editor(json!({}));
        e.forms[slot(Section::Join)] = obj(&json!({"table": "categories", "first": "products.category_id", "second": "categories.id", "selectRaw": "categories.name:category_name"}));
        e.run("addJoin", 0, &[]);
        e.forms[0] = obj(&json!({"colsNomeFisico": "w", "colsSource": "item.category.name"}));
        e.run("addField", 0, &[]);
        assert_eq!(e.fields[0]["colsSource"], "categories.name");
        assert_eq!(e.fields[0]["colsNomeFisico"], "category_name");
    }

    #[test]
    fn acao_preserva_visibilidade_por_linha() {
        let rules = json!([{"field": "status", "condition": "in", "value": ["open", "late"]}]);
        let mut e = editor(json!({}));
        e.forms[slot(Section::Action)] =
            obj(&json!({"colsNomeLogico": "Baixar", "actionValue": "baixar", "actionVisibleWhen": rules, "actionWhenHidden": "disable", "actionDisabledReason": "Ja pago"}));
        e.run("addAction", 0, &[]);
        assert_eq!(e.fields[0]["actionVisibleWhen"], rules);
        assert_eq!(e.fields[0]["actionWhenHidden"], "disable");
        assert_eq!(e.fields[0]["actionDisabledReason"], "Ja pago");
        // Ida e volta: editar a acao e grava-la de novo nao perde as chaves.
        e.run("editAction", 0, &[]);
        e.run("addAction", 0, &[]);
        assert_eq!(e.fields[0]["actionVisibleWhen"], rules);
        assert_eq!(e.fields[0]["actionWhenHidden"], "disable");
    }

    #[test]
    fn acoes_joins_regras_filtros() {
        let mut e = editor(json!({}));
        e.forms[slot(Section::Action)] = obj(&json!({"colsNomeLogico": "Abrir", "actionValue": "/x/%id%", "actionIcon": ""}));
        e.run("addAction", 0, &[]);
        assert_eq!(e.fields[0]["actionIcon"], "bx bx-link", "vazio nao sobrepoe o padrao");
        assert_eq!(e.fields[0]["colsTipo"], "action");
        e.forms[slot(Section::Join)] = obj(&json!({"table": "categories", "first": " products.category_id ", "second": "categories.id", "selectRaw": "categories.name:category_name\ncategories.code"}));
        e.run("addJoin", 0, &[]);
        assert_eq!(e.joins[0]["first"], "products.category_id");
        assert_eq!(e.joins[0]["select"][1], json!({"column": "categories.code", "alias": "categories_code"}));
        // A mesma tabela de novo: o erro do campo table.
        e.forms[slot(Section::Join)] = obj(&json!({"table": "categories"}));
        e.run("addJoin", 0, &[]);
        assert!(e.join_error.take().unwrap().contains("categories"));
        e.run("editJoin", 0, &[]);
        assert_eq!(e.forms[slot(Section::Join)]["selectRaw"], "categories.name:category_name\ncategories.code:categories_code");
        // Uma coluna com o alias do JOIN nao grava e ganha o colsSource.
        e.forms[0] = obj(&json!({"colsNomeFisico": "category_name"}));
        e.run("addField", 0, &[]);
        assert_eq!(e.fields[1]["colsGravar"], false);
        assert_eq!(e.fields[1]["colsSource"], "categories.name");
        // "brand.name" vira "brands.name" (regra 2); "a.brand.name" (regra 3) acha o alias. (O plural
        // em -ies: `plural_em_ies_e_es_casa_com_a_relacao`.)
        e.forms[slot(Section::Join)] = obj(&json!({"table": "brands", "first": "products.brand_id", "second": "brands.id", "selectRaw": "brands.name:brand_name"}));
        e.run("addJoin", 0, &[]);
        e.forms[0] = obj(&json!({"colsNomeFisico": "x", "colsSource": "brand.name"}));
        e.run("addField", 0, &[]);
        assert_eq!(e.fields[2]["colsSource"], "brands.name");
        assert_eq!(e.fields[2]["colsGravar"], false);
        e.forms[0] = obj(&json!({"colsNomeFisico": "y", "colsSource": "item.brand.name"}));
        e.run("addField", 0, &[]);
        assert_eq!(e.fields[3]["colsNomeFisico"], "brand_name");
        e.forms[0] = obj(&json!({"colsNomeFisico": "z", "colsSource": "category.name"}));
        e.run("addField", 0, &[]);
        // O JOIN de categories foi trocado pelo de brands (editJoin + addJoin): nada a resolver.
        assert_eq!(e.fields[4]["colsSource"], "category.name");
        e.forms[slot(Section::Notification)] = obj(&json!({"event": "created", "title": "  Novo %name% "}));
        e.run("addNotificationRule", 0, &[]);
        assert_eq!(e.rules[0]["title"], "Novo %name%");
        assert_eq!(e.rules[0]["audience"], "user");
        e.forms[slot(Section::Filter)] = obj(&json!({"field": "status"}));
        e.run("addCustomFilter", 0, &[]);
        e.forms[slot(Section::Style)] = obj(&json!({"field": ""}));
        e.run("addConditionStyle", 0, &[]);
        assert_eq!((e.filters.len(), e.styles.len()), (1, 0));
        e.run("removeCustomFilter", 0, &[]);
        assert!(e.filters.is_empty());
    }

    #[test]
    fn grava_com_o_merge_do_php() {
        let existing = json!({
            "crud": "Product", "custom": 1,
            "permissions": {"identifier": "x", "history": "h"},
            "exportConfig": {"asyncExport": {"enabled": true}, "chunkSize": 10},
            "totalizadores": {"columns": [{"field": "fora", "aggregate": "sum"}, {"field": "price", "aggregate": "sum"}]},
            "masterDetail": [{"model": "A", "foreignKey": "a"}, {"model": "B", "foreignKey": "b"}],
            "formDraft": {"exclude": ["x"]},
        });
        let mut e = editor(existing.clone());
        e.fields = vec![
            json!({"colsNomeFisico": "status", "colsTipo": "select", "colsSelect": "Ativo;a;;Inativo;i", "totalizadorEnabled": false, "colsPermission": "  "}),
            json!({"colsNomeFisico": "price", "totalizadorEnabled": true, "totalizadorType": "AVG"}),
            json!({"colsNomeFisico": "sd", "colsTipo": "searchdropdown", "colsSDMode": "service", "colsSDService": "Racas", "colsSDServiceMethod": "todas"}),
        ];
        e.set("permissionCreate", json!("0"));
        e.set("detailModel", json!("C"));
        e.set("detailForeignKey", json!("c"));
        e.set("broadcastType", json!("hacker"));
        let out = e.build(existing.as_object().unwrap());
        assert_eq!(out["custom"], 1, "as chaves que o editor nao conhece ficam");
        assert_eq!(out["cols"][0]["colsSelect"], json!({"Ativo": "a", "Inativo": "i"}));
        assert_eq!(out["cols"][0]["colsSelectOrder"], json!(["a", "i"]));
        assert!(out["cols"][0].get("colsPermission").is_none());
        assert!(out["cols"][1].get("totalizadorEnabled").is_none());
        assert_eq!(out["cols"][2]["colsSDTipo"], "service");
        assert_eq!(out["cols"][2]["colsSDModel"], "Racas\\todas");
        assert_eq!(out["totalizadores"]["columns"], json!([{"field": "price", "aggregate": "avg"}, {"field": "fora", "aggregate": "sum"}]));
        assert_eq!(out["totalizadores"]["enabled"], true);
        assert_eq!(out["permissions"]["history"], "h");
        assert!(out["permissions"].get("identifier").is_none());
        assert_eq!(out["permissions"]["permissionIdentifier"], "x", "migrado do legado");
        assert_eq!(out["permissions"]["create"], Value::Null, "o ?: do PHP com \"0\"");
        assert_eq!(out["exportConfig"]["asyncExport"], json!({"enabled": true, "excel": true, "pdf": false}));
        assert_eq!(out["exportConfig"]["chunkSize"], 500);
        assert_eq!(out["masterDetail"][0], json!({"model": "C", "foreignKey": "c", "title": null}));
        assert_eq!(out["masterDetail"][1]["model"], "B");
        assert_eq!(out["broadcast"]["type"], "public");
        assert_eq!(out["formDraft"], json!({"exclude": ["x"]}), "sem enabled e igual ao padrao: fica como estava");
        assert_eq!(out["crud"], "Product");
        assert_eq!(out["kanbanConfig"], Value::Null);
        // A config gravada passa no validador.
        assert!(crud_store::validate_with(&out, "products", &|_| true).is_ok());
    }

    #[test]
    fn documento_e_previa() {
        let mut e = editor(json!({"cols": [
            {"colsNomeFisico": "kind", "colsNomeLogico": "Tipo", "colsGravar": true, "colsTipo": "select", "colsSelect": {"A": "a"}, "colsRequired": "S"},
            {"colsNomeFisico": "breed", "colsGravar": "1", "colsSDDependsOn": "kind", "colsSDInitWithData": false, "colsHelpText": "ajuda"},
            {"colsNomeFisico": "x", "colsGravar": false},
            {"colsNomeFisico": "id", "colsTipo": "action", "colsGravar": true, "colsNomeLogico": "Ver"},
        ]}));
        let p = e.preview();
        assert_eq!(p["fields"].as_array().unwrap().len(), 2);
        assert_eq!(p["fields"][0]["options"], json!([{"label": "A", "value": "a"}]));
        assert_eq!(p["fields"][0]["required"], true);
        assert_eq!(p["fields"][1]["dependsOnLabel"], "Tipo");
        assert_eq!(p["fields"][1]["lazy"], true);
        assert_eq!(p["fields"][1]["help"], "ajuda");
        // O documento por cima: so as chaves que vieram, com os tipos.
        e.apply(&obj(&json!({"settings": {"cacheTtl": "60", "uiCompactMode": "1", "displayName": null}, "joins": []})));
        assert_eq!(e.settings["cacheTtl"], 60);
        assert_eq!(e.settings["uiCompactMode"], true);
        assert_eq!(e.settings["displayName"], "");
        assert_eq!(e.fields.len(), 4);
        // Placeholders: as colunas sem colsPermission e o id.
        e.fields.push(json!({"colsNomeFisico": "secret", "colsPermission": "obj"}));
        assert_eq!(e.hints()["placeholders"], json!(["kind", "breed", "x", "id"]));
        let errors = check_document(&json!({"columns": {"a": 1}, "settings": {"cacheTtl": "x", "uiCompactMode": "talvez", "displayName": 3}}));
        let fields: Vec<&str> = errors.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(fields, ["document.columns", "document.settings.displayName", "document.settings.uiCompactMode", "document.settings.cacheTtl"]);
        let errors = check_action(&obj(&json!({"form": "x", "editing": -2})), Arg::Index);
        assert_eq!(errors.len(), 3);
        assert!(check_action(&obj(&json!({"order": [2, 0, 1]})), Arg::Order).is_empty());
        assert_eq!(check_action(&obj(&json!({"order": [-1]})), Arg::Order)[0].0, "order.0");
    }

    #[test]
    fn chaves_de_permissao() {
        let rows: Vec<Map<String, Value>> = vec![
            obj(&json!({"obj_key": "valor", "obj_label": "Valor", "slug": "contratos"})),
            obj(&json!({"obj_key": "valor", "obj_label": "Valor", "slug": "pedidos"})),
            obj(&json!({"obj_key": "nota", "obj_label": "Nota", "slug": "pedidos"})),
        ];
        let out = permission_options(&rows);
        assert_eq!(out[0]["value"], "contratos::valor");
        assert_eq!(out[1]["value"], "pedidos::valor");
        assert_eq!(out[2]["value"], "nota");
        assert_eq!(out[2]["label"], "nota — Nota (pedidos)");
    }
}
