//! A config de uma tela: o mesmo JSON do ptah PHP (`crud_configs.config`), e
//! as colunas reais da tabela, que filtram tudo o que vira identificador SQL.
//!
//! Uma coluna da config entra quando existe na tabela, ou quando o valor dela
//! vem de outro lugar que o motor confere: uma relacao (`colsRelacao` +
//! `colsRelacaoExibe`, `colsRelacaoNested`), um JOIN (`colsSource`, um alias de
//! `joins[].select`) ou um agregado do `groupBy` (`groupByAggregates`). Essas
//! nunca entram no formulario.

use laravel::db::{self, col};
use serde_json::{Map, Value};

use crate::screens::Screen;

/// Atributos que nunca saem do servidor (o `$hidden` do model no PHP): nao sao
/// listados, filtrados, buscados nem ordenados, ainda que a config os tenha
/// (um campo de senha no formulario de usuarios).
pub const HIDDEN: [&str; 4] = ["password", "remember_token", "two_factor_secret", "two_factor_recovery_codes"];

/// Uma coluna da config.
#[derive(Debug, Clone)]
pub struct Col {
    pub field: String,
    pub label: String,
    pub kind: String,
    pub renderer: Option<String>,
    pub align: Option<String>,
    /// Aparece como ordenavel (e o `sortBy` do schema).
    pub sortable: bool,
    /// O tipo da coluna no banco (`information_schema.columns.data_type`); vazio fora da tabela.
    pub data_type: String,
    pub nullable: bool,
    /// Formulario: grava (`colsGravar`), editavel (`colsEditableForm`).
    pub writable: bool,
    pub editable: bool,
    pub required: bool,
    pub help: Option<String>,
    pub placeholder: Option<String>,
    pub block: Option<String>,
    pub default: Option<Value>,
    /// `colsSelect` do ptah: `{ "Rotulo": "valor" }`.
    pub options: Option<Vec<(String, String)>>,
    pub rules: Vec<String>,
    /// Existe na tabela da tela.
    pub real: bool,
    /// `colsVisibleList`: comeca visivel na listagem.
    pub visible: bool,
    /// `colsIsFilterable` (lido como o PHP: true, "S", 1, "1").
    pub filterable: bool,
    /// O JSON inteiro da coluna, para as chaves que so a listagem le.
    pub raw: Map<String, Value>,
}

impl Col {
    /// A busca de texto (LIKE) so vale em coluna de texto do banco.
    pub fn is_text(&self) -> bool {
        TEXT_TYPES.contains(&self.data_type.as_str())
    }

    /// Aparece no formulario de criar/editar (`getFormViewCols` do PHP): as editaveis (`colsGravar`
    /// e `colsEditableForm`) e as `colsReadonly`, mesmo com `colsGravar: false` — mostradas, nunca
    /// gravadas (`saved`).
    pub fn in_form(&self) -> bool {
        (self.real || crate::links::is(self)) && !AUTOMATIC.contains(&self.field.as_str()) && (is_true(self.get("colsReadonly")) || (self.writable && self.editable))
    }

    /// O formulario grava este campo (`getFormCols` do PHP).
    pub fn saved(&self) -> bool {
        self.in_form() && self.writable && self.editable
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.raw.get(key).filter(|v| !v.is_null())
    }

    /// Uma chave de texto (`""` quando falta ou nao e texto/numero).
    pub fn text(&self, key: &str) -> String {
        self.get(key).map(scalar_text).unwrap_or_default()
    }

    /// `ptahBool` do PHP: true, "S", 1, "1".
    pub fn flag(&self, key: &str) -> bool {
        ptah_bool(self.get(key))
    }

    /// `colsRelacao` + `colsRelacaoExibe`, os dois preenchidos.
    pub fn relation(&self) -> Option<(String, String)> {
        let rel = self.text("colsRelacao");
        let shown = self.text("colsRelacaoExibe");
        (!rel.is_empty() && !shown.is_empty()).then_some((rel, shown))
    }

    /// `colsSource`: a coluna qualificada de um JOIN.
    pub fn source(&self) -> Option<String> {
        Some(self.text("colsSource")).filter(|s| !s.is_empty())
    }

    /// Dinheiro guardado em centavos (`colsRenderer` money + `colsRendererCents`).
    pub fn cents(&self) -> bool {
        self.renderer.as_deref() == Some("money") && truthy_filter(self.get("colsRendererCents"))
    }

    /// `colsFilterMultiple` num select ou searchdropdown (1.63.0).
    pub fn multiple(&self) -> bool {
        matches!(self.kind.as_str(), "select" | "searchdropdown" | "manytomany") && self.flag("colsFilterMultiple")
    }

    /// `colsSearchable: false` tira a coluna da busca global.
    pub fn searchable(&self) -> bool {
        !matches!(self.get("colsSearchable"), Some(Value::Bool(false)))
            && !matches!(self.get("colsSearchable").and_then(Value::as_str), Some("N" | "n" | "0" | "false"))
            && self.get("colsSearchable").and_then(Value::as_i64) != Some(0)
    }
}

#[derive(Debug, Clone)]
pub struct ScreenConfig {
    pub title: String,
    pub title_singular: String,
    pub feminine: bool,
    pub cols: Vec<Col>,
    /// Todas as colunas reais da tabela (nome, tipo), inclusive as fora da config.
    pub columns: Vec<(String, String)>,
    pub per_page: u64,
    pub sort: String,
    pub direction: String,
    /// A tabela da tela.
    pub table: String,
    /// A config salva inteira (as chaves de topo: totalizadores, groupBreak, joins...).
    pub raw: Value,
    /// As colunas `colsTipo: action` (acoes de linha), na ordem da config.
    pub actions: Vec<Map<String, Value>>,
    /// As colunas da tabela com DEFAULT no banco (`information_schema.columns.column_default`).
    pub defaults: Vec<String>,
    /// O DEFAULT de cada uma delas, como o banco o escreve (`true`, `'open'::character varying`).
    pub default_values: Vec<(String, String)>,
    /// As colunas negadas a esta pessoa (`colsPermission`, o modulo de permissoes): ja fora de
    /// `cols`; a lista fica para o que le campos por nome (ordem, data rapida, agregados, linhas).
    pub denied: Vec<String>,
    /// As colunas escondidas desta tabela alem das de sempre (`Screen::hidden`).
    pub hidden: Vec<String>,
    /// Os campos `password` gravados sem hash (`Screen::password_without_hash`).
    pub unhashed: Vec<String>,
}

impl ScreenConfig {
    pub fn has_column(&self, name: &str) -> bool {
        self.columns.iter().any(|(column, _)| column == name)
    }

    pub fn column_type(&self, name: &str) -> Option<&str> {
        self.columns.iter().find(|(column, _)| column == name).map(|(_, kind)| kind.as_str())
    }

    /// A tabela tem lixeira (`deleted_at`): excluir marca, e a lista esconde.
    pub fn soft_deletes(&self) -> bool {
        self.has_column("deleted_at")
    }

    /// A coluna tem DEFAULT no banco.
    pub fn has_default(&self, name: &str) -> bool {
        self.defaults.iter().any(|d| d == name)
    }

    /// `fieldIsRequired` (1.61.0): o `*` do formulario. `colsRequired`, ou uma coluna NOT NULL
    /// sem DEFAULT (fora imagem, senha, booleano e as colunas do motor). So o desenho: a
    /// validacao continua seguindo `colsRequired` (um hook pode preencher o campo).
    pub fn field_is_required(&self, c: &Col) -> bool {
        if c.required {
            return true;
        }
        if c.field.is_empty() || c.field.contains('.') || matches!(c.kind.as_str(), "image" | "password" | "boolean") || AUTOMATIC.contains(&c.field.as_str()) || c.field == "remember_token" {
            return false;
        }
        c.real && !c.nullable && !self.has_default(&c.field)
    }

    pub fn form(&self) -> impl Iterator<Item = &Col> {
        self.cols.iter().filter(|c| c.in_form())
    }

    pub fn find(&self, field: &str) -> Option<&Col> {
        self.cols.iter().find(|c| c.field == field)
    }

    /// Um atributo que nunca sai do servidor: os de sempre (`HIDDEN`) e os da tabela (`Screen::hidden`).
    pub fn is_hidden(&self, field: &str) -> bool {
        HIDDEN.contains(&field) || self.hidden.iter().any(|h| h == field)
    }

    /// O campo so se escreve: abre vazio no formulario, e vazio ao gravar mantem o valor atual
    /// (`colsTipo: password` e as colunas escondidas).
    pub fn write_only(&self, c: &Col) -> bool {
        c.kind == "password" || self.is_hidden(&c.field)
    }

    /// Uma chave de topo da config.
    pub fn key(&self, key: &str) -> Option<&Value> {
        self.raw.get(key).filter(|v| !v.is_null())
    }

    /// `permissions.show*Button` lido como o PHP (`permissionFlagOn`): ausente e ligado.
    pub fn allows(&self, intent: &str) -> bool {
        let flag = match intent {
            "create" => "showCreateButton",
            "update" => "showEditButton",
            "delete" => "showDeleteButton",
            "restore" => "showTrashButton",
            _ => return true,
        };
        flag_on(self.raw.get("permissions").and_then(|p| p.get(flag)))
    }

    /// O nome de Gate de `permissions.<create|edit|delete|restore|export>` (vazio: nenhum).
    pub fn permission_gate(&self, intent: &str) -> Option<String> {
        let key = match intent {
            "update" => "edit",
            other => other,
        };
        self.raw
            .get("permissions")
            .and_then(|p| p.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }
}

const TEXT_TYPES: [&str; 4] = ["text", "character varying", "character", "citext"];
/// Preenchidas pelo motor, nunca pelo formulario.
const AUTOMATIC: [&str; 7] = ["id", "created_at", "updated_at", "deleted_at", "created_by", "updated_by", "deleted_by"];

pub async fn load(screen: &Screen) -> laravel::Result<Option<ScreenConfig>> {
    let described: Vec<(String, String, String, Option<String>)> = if crate::dialect::mysql() {
        let yes = |yes: bool| if yes { "YES" } else { "NO" }.to_owned();
        crate::dialect::describe(&screen.table).await?.into_iter().map(|c| (c.name, c.data_type, yes(c.nullable), c.default)).collect()
    } else { db::table("information_schema.columns")
        .select(["column_name", "data_type", "is_nullable", "column_default"])
        .filter(col("table_schema").eq("public") & col("table_name").eq(screen.table.clone()))
        .order_by(col("ordinal_position").asc())
        .get::<(String, String, String, Option<String>)>()
        .await? };
    let default_values: Vec<(String, String)> = described
        .iter()
        .filter_map(|(n, _, _, d)| d.as_deref().filter(|d| !d.trim().is_empty()).map(|d| (n.clone(), d.to_owned())))
        .collect();
    let defaults: Vec<String> = default_values.iter().map(|(n, _)| n.clone()).collect();
    let columns: Vec<(String, String, String)> = described.into_iter().map(|(n, t, null, _)| (n, t, null)).collect();

    if columns.is_empty() {
        return Ok(None);
    }

    // A config da rota da tela e, sem ela, a global (`CrudConfigService::find` do PHP).
    let mut stored = screen.or_default(Value::clone(&*crate::crud_store::current(&screen.table, &screen.route()).await?));
    crate::plugin::read_types(&screen.key, &mut stored);

    let mut cfg = build(screen, &columns, stored);
    cfg.defaults = defaults;
    cfg.default_values = default_values;
    Ok(Some(cfg))
}

/// A config a partir das colunas reais e do JSON salvo (sem banco: os testes usam direto).
pub fn build(screen: &Screen, columns: &[(String, String, String)], stored: Value) -> ScreenConfig {
    let real = |name: &str| columns.iter().find(|(column, _, _)| column == name);
    let aliases = aliases(&stored);
    let mut cols = Vec::new();
    let mut actions = Vec::new();

    match stored.get("cols").and_then(Value::as_array) {
        Some(declared) => {
            for c in declared {
                let Some(raw) = c.as_object() else { continue };
                let field = text(c, "colsNomeFisico");
                if text(c, "colsTipo") == "action" {
                    actions.push(raw.clone());
                    continue;
                }
                if field.is_empty() {
                    continue;
                }
                // Os vinculos sao linhas de outra tabela, mesmo que esta tenha uma coluna com o nome.
                let links = text(c, "colsTipo") == "manytomany";
                if links && crate::links::missing(c).is_some() {
                    continue;
                }
                let found = real(&field).filter(|_| !links);
                let derived = !text(c, "colsRelacaoNested").is_empty()
                    || (!text(c, "colsRelacao").is_empty() && !text(c, "colsRelacaoExibe").is_empty())
                    || !text(c, "colsSource").is_empty()
                    || aliases.contains(&field);
                if found.is_none() && !derived && !links {
                    continue;
                }
                let (data_type, nullable) = found.map_or((String::new(), true), |(_, t, n)| (t.clone(), n == "YES"));
                let order_by = c.get("colsOrderBy");
                let kind = non_empty(text(c, "colsTipo")).unwrap_or_else(|| "text".into());
                // As linhas de uma lista sao JSON: nao ha por que ordenar ou filtrar.
                let listed = kind != "repeater";
                cols.push(Col {
                    label: non_empty(text(c, "colsNomeLogico")).unwrap_or_else(|| field.clone()),
                    renderer: non_empty(text(c, "colsRenderer")),
                    align: alignment(c.get("colsAlign")),
                    // Ordenavel como o PHP (sortableColumns): sem ponto no nome e sem metodo
                    // customizado. `colsOrderBy: false` (o legado booleano) desliga.
                    sortable: listed && !links && !field.contains('.') && text(c, "colsMetodoCustom").is_empty() && !is_false(order_by),
                    data_type,
                    nullable,
                    writable: (links || found.is_some()) && !is_false(c.get("colsGravar")),
                    editable: !is_false(c.get("colsEditableForm")) && !is_true(c.get("colsReadonly")),
                    required: is_true(c.get("colsRequired")),
                    help: non_empty(text(c, "colsHelpText")),
                    placeholder: non_empty(text(c, "colsPlaceholder")),
                    block: non_empty(text(c, "colsFormBlock")),
                    default: c.get("colsDefaultValue").cloned().filter(|v| !v.is_null()),
                    options: select_options(c.get("colsSelect"), option_order(c).as_ref()),
                    rules: c
                        .get("colsValidations")
                        .and_then(Value::as_array)
                        .map(|rules| rules.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                        .unwrap_or_default(),
                    real: found.is_some(),
                    visible: c.get("colsVisibleList").is_none_or(|v| v.is_null() || ptah_bool(Some(v))),
                    filterable: listed && ptah_bool(c.get("colsIsFilterable")),
                    raw: raw.clone(),
                    kind,
                    field,
                });
            }
        }
        // Sem config salva: todas as colunas, como o ptah faz numa tela nova.
        None => {
            for (field, data_type, nullable) in columns {
                cols.push(Col {
                    field: field.clone(),
                    label: field.clone(),
                    kind: "text".into(),
                    renderer: None,
                    align: None,
                    sortable: true,
                    data_type: data_type.clone(),
                    nullable: nullable == "YES",
                    writable: true,
                    editable: true,
                    required: nullable != "YES",
                    help: None,
                    placeholder: None,
                    block: None,
                    default: None,
                    options: None,
                    rules: Vec::new(),
                    real: true,
                    visible: true,
                    // Como o `CrudConfigGenerator` do PHP (`colsIsFilterable: true`): o painel de
                    // filtros e o "filtrar por este valor" valem numa tela sem config salva.
                    filterable: true,
                    raw: Map::new(),
                });
            }
        }
    }

    let ui = stored.get("uiPreferences").cloned().unwrap_or(Value::Null);
    let sort = non_empty(text(&ui, "defaultSort")).unwrap_or_else(|| "id".into());
    // O padrao do PHP (defaultSort): `id DESC`.
    let direction = if text(&ui, "defaultDirection").eq_ignore_ascii_case("asc") { "ASC" } else { "DESC" };

    ScreenConfig {
        title: non_empty(text(&stored, "displayName")).unwrap_or_else(|| screen.key.clone()),
        title_singular: non_empty(text(&stored, "displayNameSingular"))
            .or_else(|| non_empty(text(&stored, "displayName")))
            .unwrap_or_else(|| screen.key.clone()),
        feminine: text(&stored, "displayNameGender").eq_ignore_ascii_case("f"),
        cols,
        columns: columns.iter().map(|(name, kind, _)| (name.clone(), kind.clone())).collect(),
        per_page: ui.get("perPage").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(25).clamp(1, 200),
        sort,
        direction: direction.into(),
        table: screen.table.clone(),
        raw: stored,
        actions,
        defaults: Vec::new(),
        default_values: Vec::new(),
        denied: Vec::new(),
        hidden: {
            let mut hidden = screen.hidden.clone();
            for c in crate::screens::hidden_columns(&screen.table) {
                if !hidden.contains(&c) {
                    hidden.push(c);
                }
            }
            hidden
        },
        unhashed: screen.unhashed.clone(),
    }
}

/// A ordem das opcoes (`SelectOptions::ordered` do PHP 1.69.3): `colsSelectOrder` e, sem ela, os
/// `value` de `colsRendererBadges` (uma lista, que o banco nao reordena).
pub(crate) fn option_order(c: &Value) -> Option<Value> {
    if let Some(order) = c.get("colsSelectOrder").filter(|o| o.as_array().is_some_and(|a| !a.is_empty())) {
        return Some(order.clone());
    }
    let badges = c.get("colsRendererBadges")?.as_array()?;
    let values: Vec<Value> = badges.iter().filter_map(|b| b.get("value").filter(|v| matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_))).cloned()).collect();
    (!values.is_empty()).then_some(Value::Array(values))
}

/// `colsSelect` como lista (rotulo, valor), NA ORDEM configurada (SelectOptions do PHP).
///
/// O `crud_configs.config` e jsonb: o PostgreSQL guarda as chaves de um objeto na ordem
/// dele (as curtas primeiro), e `{"Cachorro": "dog", "Gato": "cat", "Ave": "bird"}` voltava
/// como Ave, Gato, Cachorro. A ordem que a pessoa quer sobrevive de dois jeitos:
///  - `colsSelect` como lista: `[{"label": "Cachorro", "value": "dog"}, ...]`, `["dog", "cat"]`
///    ou o texto `"dog:Cachorro,cat:Gato"` (as formas que o SelectOptions do PHP aceita);
///  - `colsSelectOrder`: a lista dos valores (ou rotulos) na ordem certa, ao lado do mapa.
pub fn select_options(raw: Option<&Value>, order: Option<&Value>) -> Option<Vec<(String, String)>> {
    let mut items: Vec<(String, String)> = Vec::new();
    let mut push = |label: String, value: String| {
        if !items.iter().any(|(_, v)| *v == value) {
            items.push((label, value));
        }
    };
    match raw {
        Some(Value::Object(map)) => {
            for (label, value) in map {
                if matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_)) {
                    push(label.clone(), scalar_text(value));
                }
            }
        }
        Some(Value::Array(list)) => {
            for item in list {
                match item {
                    Value::Object(o) => {
                        let Some(value) = o.get("value").filter(|v| !v.is_null()).map(scalar_text) else { continue };
                        let label = o.get("label").map(scalar_text).filter(|l| !l.is_empty()).unwrap_or_else(|| humanize_option(&value));
                        push(label, value);
                    }
                    Value::String(_) | Value::Number(_) | Value::Bool(_) => {
                        let value = scalar_text(item);
                        push(humanize_option(&value), value);
                    }
                    _ => {}
                }
            }
        }
        Some(Value::String(text)) => {
            for entry in text.split(',').map(str::trim).filter(|e| !e.is_empty()) {
                match entry.split_once(':').map(|(v, l)| (v.trim(), l.trim())) {
                    Some((value, label)) if !value.is_empty() && !label.is_empty() => push(label.to_owned(), value.to_owned()),
                    _ => push(humanize_option(entry), entry.to_owned()),
                }
            }
        }
        _ => {}
    }
    if let Some(Value::Array(wanted)) = order {
        let mut ordered = Vec::with_capacity(items.len());
        for key in wanted.iter().map(scalar_text) {
            if let Some(at) = items.iter().position(|(l, v)| *v == key || *l == key) {
                ordered.push(items.remove(at));
            }
        }
        ordered.append(&mut items);
        items = ordered;
    }
    (!items.is_empty()).then_some(items)
}

/// `LabelHumanizer::make` de uma opcao sem rotulo: `in_progress` -> `In Progress`.
fn humanize_option(value: &str) -> String {
    value
        .split(['_', '-', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            chars.next().map_or_else(String::new, |c| c.to_uppercase().collect::<String>() + chars.as_str())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Os nomes que existem so no resultado da consulta: os alias de `joins[].select` e de
/// `groupByAggregates` (`count` para o COUNT(*)).
fn aliases(stored: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for join in stored.get("joins").and_then(Value::as_array).into_iter().flatten() {
        for sel in join.get("select").and_then(Value::as_array).into_iter().flatten() {
            let alias = text(sel, "alias");
            if !alias.is_empty() {
                out.push(alias);
            }
        }
    }
    for agg in stored.get("groupByAggregates").and_then(Value::as_array).into_iter().flatten() {
        let field = text(agg, "field");
        let alias = non_empty(text(agg, "alias")).unwrap_or_else(|| if field == "*" { "count".into() } else { field });
        if !alias.is_empty() {
            out.push(alias);
        }
    }
    out
}

/// `colsAlign` guarda uma classe CSS da tabela Livewire (`text-center`); o cliente recebe o alinhamento.
fn alignment(align: Option<&Value>) -> Option<String> {
    let align = align?.as_str()?;
    Some(
        if align.contains("center") {
            "center"
        } else if align.contains("end") || align.contains("right") {
            "right"
        } else {
            "left"
        }
        .into(),
    )
}

pub(crate) fn text(value: &Value, key: &str) -> String {
    value.get(key).map(scalar_text).unwrap_or_default()
}

fn non_empty(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}

/// `Scalar::text` do PHP: booleano vira "1"/"0", texto e numero como sao, o resto vazio.
pub(crate) fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => if *b { "1".into() } else { "0".into() },
        _ => String::new(),
    }
}

/// O ptah PHP aceita `false`, `"N"`, `0`… para desligar uma chave.
fn is_false(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Bool(false))) || matches!(value.and_then(Value::as_str), Some("N" | "n" | "false" | "0"))
        || value.and_then(Value::as_i64) == Some(0)
}

fn is_true(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Bool(true))) || matches!(value.and_then(Value::as_str), Some("S" | "s" | "true" | "1"))
        || value.and_then(Value::as_i64) == Some(1)
}

/// `ptahBool` do PHP, estrito: true, "S", 1, "1".
pub(crate) fn ptah_bool(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "S" || s == "1",
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        _ => false,
    }
}

/// `filter_var(..., FILTER_VALIDATE_BOOLEAN)`: "1", "true", "on", "yes" e true.
pub(crate) fn truthy_filter(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(Value::String(s)) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes"),
        _ => false,
    }
}

/// `permissionFlagOn`: ausente e ligado; "false", "0", "no", "off" desligam.
fn flag_on(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(other) => !matches!(scalar_text(other).trim().to_ascii_lowercase().as_str(), "false" | "0" | "no" | "off"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn screen() -> Screen {
        Screen::new("orders", "orders")
    }

    fn columns() -> Vec<(String, String, String)> {
        [("id", "bigint"), ("customer_id", "bigint"), ("status", "character varying"), ("password", "character varying")]
            .iter()
            .map(|(n, t)| ((*n).into(), (*t).into(), "NO".into()))
            .collect()
    }

    #[test]
    fn colunas_reais_relacoes_e_alias() {
        let cfg = build(
            &screen(),
            &columns(),
            json!({
                "cols": [
                    {"colsNomeFisico": "id", "colsAlign": "text-end"},
                    {"colsNomeFisico": "customer_id", "colsRelacao": "customer", "colsRelacaoExibe": "name", "colsIsFilterable": "S"},
                    {"colsNomeFisico": "customer_city", "colsRelacaoNested": "customer.city.name"},
                    {"colsNomeFisico": "supplier_name", "colsSource": "suppliers.name"},
                    {"colsNomeFisico": "gigs"},
                    {"colsNomeFisico": "nao_existe"},
                    {"colsNomeFisico": "id", "colsTipo": "action", "actionValue": "/x/%id%"}
                ],
                "groupByAggregates": [{"field": "*", "aggregate": "count", "alias": "gigs"}],
                "permissions": {"showTrashButton": "false", "edit": "orders.edit"}
            }),
        );
        let fields: Vec<_> = cfg.cols.iter().map(|c| c.field.as_str()).collect();
        assert_eq!(fields, ["id", "customer_id", "customer_city", "supplier_name", "gigs"]);
        assert_eq!(cfg.actions.len(), 1);
        assert_eq!(cfg.cols[0].align.as_deref(), Some("right"));
        assert!(cfg.cols[1].filterable && cfg.cols[1].real);
        assert!(!cfg.cols[2].real && !cfg.cols[2].in_form());
        assert_eq!(cfg.direction, "DESC", "o padrao do PHP e id DESC");
        assert!(!cfg.allows("restore"));
        assert!(cfg.allows("delete"));
        assert_eq!(cfg.permission_gate("update").as_deref(), Some("orders.edit"));
    }

    #[test]
    fn tela_sem_config_comeca_com_todas_as_colunas_filtraveis() {
        let cfg = build(&screen(), &columns(), Value::Null);
        assert_eq!(cfg.cols.len(), 4);
        assert!(cfg.cols.iter().all(|c| c.filterable && c.real), "o colsIsFilterable: true do gerador do PHP");
    }

    #[test]
    fn opcoes_na_ordem_configurada() {
        let labels = |o: Option<Vec<(String, String)>>| o.unwrap().into_iter().map(|(l, v)| format!("{l}={v}")).collect::<Vec<_>>();
        // O mapa reordenado pelo jsonb volta na ordem de colsSelectOrder.
        let map = json!({"Ave": "bird", "Gato": "cat", "Cachorro": "dog"});
        assert_eq!(labels(select_options(Some(&map), Some(&json!(["dog", "cat", "bird"])))), ["Cachorro=dog", "Gato=cat", "Ave=bird"]);
        // Um valor esquecido na ordem vai para o fim; um rotulo tambem serve de chave.
        assert_eq!(labels(select_options(Some(&map), Some(&json!(["Gato"])))), ["Gato=cat", "Ave=bird", "Cachorro=dog"]);
        // Lista de objetos, lista simples e o texto do CLI.
        assert_eq!(labels(select_options(Some(&json!([{"label": "Z", "value": "z"}, {"value": "in_progress"}])), None)), ["Z=z", "In Progress=in_progress"]);
        assert_eq!(labels(select_options(Some(&json!(["open", 2])), None)), ["Open=open", "2=2"]);
        assert_eq!(labels(select_options(Some(&json!("open:Aberto: urgente,closed")), None)), ["Aberto: urgente=open", "Closed=closed"]);
        assert!(select_options(Some(&json!({})), None).is_none());
        // Sem colsSelectOrder, a ordem dos badges (uma lista; o banco reordena o mapa).
        let col = json!({"colsSelect": {"Pronto": "ready", "Entregue": "delivered", "Aguardando pagamento": "pending"},
            "colsRendererBadges": [{"value": "pending"}, {"value": "ready"}, {"value": "delivered"}]});
        assert_eq!(labels(select_options(col.get("colsSelect"), option_order(&col).as_ref())), ["Aguardando pagamento=pending", "Pronto=ready", "Entregue=delivered"]);
        let both = json!({"colsSelectOrder": ["delivered"], "colsRendererBadges": [{"value": "pending"}]});
        assert_eq!(option_order(&both), Some(json!(["delivered"])), "colsSelectOrder vence os badges");
    }
}
