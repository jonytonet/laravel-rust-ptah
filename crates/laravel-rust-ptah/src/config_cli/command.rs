//! `ptah:config {tela}` (o ConfigCommand do ptah PHP).

use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

use super::parsers::{self, ParsedColumn};
use super::{resolve_table, table, wizard};
use crate::crud_store;
use crate::{listing_charts, listing_tabs};

pub(crate) const SECTIONS: [&str; 9] = ["columns", "actions", "filters", "styles", "joins", "tabs", "charts", "general", "permissions"];

/// `getSectionsToProcess`: `--only`/`--skip` (virgula ou repetido); uma secao desconhecida recusa.
pub(crate) fn sections(only: &[String], skip: &[String]) -> Result<Vec<&'static str>, String> {
    let split = |values: &[String]| -> Result<Vec<String>, String> {
        let names: Vec<String> = values.iter().flat_map(|v| v.split(',')).map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned).collect();
        let unknown: Vec<&String> = names.iter().filter(|n| !SECTIONS.contains(&n.as_str())).collect();
        if !unknown.is_empty() {
            return Err(format!(
                "Unknown section(s): {}. Valid: {}.",
                unknown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
                SECTIONS.join(", ")
            ));
        }
        Ok(names)
    };
    if !only.is_empty() {
        let names = split(only)?;
        return Ok(SECTIONS.iter().copied().filter(|s| names.iter().any(|n| n == s)).collect());
    }
    if !skip.is_empty() {
        let names = split(skip)?;
        return Ok(SECTIONS.iter().copied().filter(|s| !names.iter().any(|n| n == s)).collect());
    }
    Ok(SECTIONS.to_vec())
}

/// A config em edicao e o que o comando faz com ela (os `upsert*` do PHP).
pub(crate) struct Editing {
    pub config: Value,
    pub warnings: Vec<String>,
}

impl Editing {
    pub fn new(config: Value) -> Self {
        Self { config: if config.is_object() { config } else { json!({}) }, warnings: Vec::new() }
    }

    fn root(&mut self) -> &mut Map<String, Value> {
        self.config.as_object_mut().expect("objeto")
    }

    /// A mesma `key` de novo troca a aba, ou o grafico.
    fn put_keyed(&mut self, section: &str, item: Value) {
        let list = self.list(section);
        match list.iter_mut().find(|old| old.get("key") == item.get("key")) {
            Some(found) => *found = item,
            None => list.push(item),
        }
    }

    fn list(&mut self, key: &str) -> &mut Vec<Value> {
        let root = self.root();
        let entry = root.entry(key.to_owned()).or_insert_with(|| json!([]));
        if !entry.is_array() {
            let values: Vec<Value> = entry.as_object().map(|o| o.values().cloned().collect()).unwrap_or_default();
            *entry = Value::Array(values);
        }
        entry.as_array_mut().expect("lista")
    }

    /// `moveTotalizerToScreen`: `totalizer=` vai para `totalizadores.columns`.
    fn move_totalizer(&mut self, column: &mut Map<String, Value>) {
        let field = column.get("colsNomeFisico").map(crate::config::scalar_text).unwrap_or_default();
        for inert in ["totalizadorFormat", "totalizadorLabel"] {
            if column.contains_key(inert) {
                self.warnings.push(format!("  column '{field}': {inert} has no effect — the total uses the column's own renderer. Ignored."));
            }
        }
        if let Some(aggregate) = column.get("totalizadorType").and_then(Value::as_str).filter(|a| !a.is_empty()).map(str::to_lowercase)
            && !field.is_empty()
        {
            let mut columns: Vec<Value> = parsers::data_get(&self.config, "totalizadores.columns")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|c| c.get("field").and_then(Value::as_str) != Some(field.as_str()))
                .collect();
            columns.push(json!({"field": field, "aggregate": aggregate}));
            parsers::data_set(&mut self.config, "totalizadores.enabled", json!(true));
            parsers::data_set(&mut self.config, "totalizadores.columns", Value::Array(columns));
        }
        for key in ["totalizadorType", "totalizadorEnabled", "totalizadorFormat", "totalizadorLabel"] {
            column.remove(key);
        }
    }

    /// `upsertColumn`: acrescenta, ou mescla na coluna do mesmo campo SO o que a definicao disse
    /// (`explicit` None = o assistente: tudo). Devolve "added"/"updated".
    pub fn upsert_column(&mut self, mut column: Map<String, Value>, explicit: Option<&[String]>, unknown: &[String]) -> &'static str {
        let field = column.get("colsNomeFisico").map(crate::config::scalar_text).unwrap_or_else(|| "?".into());
        for key in unknown {
            let suggestion = parsers::suggestion_for(key);
            self.warnings.push(format!(
                "  unknown option '{key}' on column '{field}' — it is stored but nothing reads it{}",
                suggestion.map_or(String::new(), |s| format!("; did you mean `{s}`?"))
            ));
        }
        self.move_totalizer(&mut column);
        let name = column.get("colsNomeFisico").cloned();
        let cols = self.list("cols");
        if let Some(name) = name.filter(|n| !n.is_null()) {
            for existing in cols.iter_mut() {
                if existing.get("colsNomeFisico") != Some(&name) {
                    continue;
                }
                // Uma acao e uma coluna do campo `id`: `--column=id:...` nao fala dela.
                let is_action = |kind: Option<&Value>| kind.and_then(Value::as_str) == Some("action");
                if is_action(existing.get("colsTipo")) && !is_action(column.get("colsTipo")) {
                    continue;
                }
                let target = existing.as_object_mut().expect("coluna");
                // A ordem das opcoes de antes ordenaria as novas; o `write` grava a delas.
                if column.contains_key("colsSelect") {
                    target.remove("colsSelectOrder");
                }
                for (k, v) in column {
                    if explicit.is_none_or(|e| e.iter().any(|x| *x == k)) {
                        target.insert(k, v);
                    }
                }
                return "updated";
            }
        }
        cols.push(Value::Object(column));
        "added"
    }

    /// `upsertAction`: a acao como coluna `action`, trocada pelo rotulo se ja existe.
    pub fn upsert_action(&mut self, action: &Map<String, Value>) -> &'static str {
        let column = parsers::action_as_column(action);
        let label = column.get("colsNomeLogico").cloned();
        let cols = self.list("cols");
        for existing in cols.iter_mut() {
            if existing.get("colsTipo").and_then(Value::as_str) == Some("action") && existing.get("colsNomeLogico") == label.as_ref() {
                *existing = Value::Object(column);
                return "updated";
            }
        }
        cols.push(Value::Object(column));
        "added"
    }

    pub fn push(&mut self, key: &str, value: Value) {
        self.list(key).push(value);
    }

    /// As contagens do resumo.
    pub fn summary(&self) -> [usize; 5] {
        let count = |k: &str| self.config.get(k).and_then(Value::as_array).map_or(0, Vec::len);
        let actions = self.config.get("cols").and_then(Value::as_array).map_or(0, |c| c.iter().filter(|c| c.get("colsTipo").and_then(Value::as_str) == Some("action")).count());
        [count("cols"), actions, count("customFilters"), count("contitionStyles"), count("joins")]
    }
}

/// A config salva de `(tabela, rota)` (com a global de reserva) ou a padrao do PHP.
pub(crate) async fn load(table: &str, route: &str) -> laravel::Result<Value> {
    Ok(match crud_store::find(table, route).await? {
        Some(row) if row.config.is_object() => row.config,
        _ => crate::screens::by_table(table).and_then(|screen| screen.defaults).unwrap_or_else(|| json!({"cols": [], "joins": [], "permissions": []})),
    })
}

/// Valida e grava; recusada, mostra o quadro do erro e devolve false.
pub(crate) async fn save(console: &mut Console, table: &str, config: &Value, route: &str) -> laravel::Result<bool> {
    match crud_store::save(table, config, route).await? {
        Ok(()) => Ok(true),
        Err(e) => {
            console.new_line();
            console.line(e.cli());
            console.new_line();
            Ok(false)
        }
    }
}

fn print_summary(console: &mut Console, editing: &Editing) {
    let [cols, actions, filters, styles, joins] = editing.summary();
    console.new_line();
    console.info("Configuration Summary:");
    console.line(format!("- Columns: {cols}"));
    console.line(format!("- Actions: {actions}"));
    console.line(format!("- Filters: {filters}"));
    console.line(format!("- Styles: {styles}"));
    console.line(format!("- Joins: {joins}"));
    let tabs = listing_tabs::items(editing.config.get("tabs")).len();
    if tabs > 0 {
        console.line(format!("- Tabs: {tabs}"));
    }
    let charts = listing_tabs::items(editing.config.get("charts")).len();
    if charts > 0 {
        console.line(format!("- Charts: {charts}"));
    }
    console.new_line();
}

fn flush(console: &mut Console, editing: &mut Editing) {
    for w in std::mem::take(&mut editing.warnings) {
        console.warn(w);
    }
}

/// As opcoes declarativas, aplicadas na config (o `processDeclarativeMode`). Err: um parser recusou.
#[allow(clippy::too_many_arguments)]
pub(crate) fn declarative(
    console: &mut Console,
    editing: &mut Editing,
    sections: &[&str],
    columns: &[String],
    actions: &[String],
    filters: &[String],
    styles: &[String],
    joins: &[String],
    tabs: &[String],
    charts: &[String],
    sets: &[String],
    permissions: &[String],
) -> Result<(), String> {
    if sections.contains(&"columns") && !columns.is_empty() {
        console.info("Processing columns...");
        for definition in columns {
            let ParsedColumn { column, explicit, unknown } = parsers::parse_column(definition);
            let field = column.get("colsNomeFisico").map(crate::config::scalar_text).unwrap_or_default();
            let outcome = editing.upsert_column(column, Some(&explicit), &unknown);
            flush(console, editing);
            console.line(format!("  {outcome} column '{field}'"));
        }
    }
    if sections.contains(&"actions") && !actions.is_empty() {
        console.info("Processing actions...");
        for definition in actions {
            let parsed = parsers::parse_action(definition)?;
            let outcome = editing.upsert_action(&parsed);
            console.line(format!("  {outcome} action '{}'", crate::config::scalar_text(&parsed["colsNomeLogico"])));
        }
    }
    if sections.contains(&"filters") && !filters.is_empty() {
        console.info("Processing filters...");
        for definition in filters {
            let discarded = parsers::discarded_filter_tokens(definition);
            if !discarded.is_empty() {
                console.warn(format!(
                    "  --filter \"{definition}\": ignored {} — after field:type only key=value is read (operator=LIKE, label=…). See: ptah:docs filter",
                    discarded.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(", ")
                ));
            }
            editing.push("customFilters", Value::Object(parsers::parse_filter(definition)));
        }
    }
    if sections.contains(&"styles") && !styles.is_empty() {
        console.info("Processing styles...");
        for definition in styles {
            editing.push("contitionStyles", Value::Object(parsers::parse_style(definition)?));
        }
    }
    if sections.contains(&"joins") && !joins.is_empty() {
        console.info("Processing joins...");
        for definition in joins {
            editing.push("joins", Value::Object(parsers::parse_join(definition)?));
        }
    }
    if sections.contains(&"tabs") && !tabs.is_empty() {
        console.info("Processing tabs...");
        for definition in tabs {
            let tab = listing_tabs::parse(definition);
            if let Some(problem) = listing_tabs::problem(&tab) {
                return Err(format!("--tab \"{definition}\": {problem}."));
            }
            editing.put_keyed("tabs", tab);
        }
    }
    if sections.contains(&"charts") && !charts.is_empty() {
        console.info("Processing charts...");
        for definition in charts {
            let chart = listing_charts::parse(definition);
            if let Some(problem) = listing_charts::problem(&chart) {
                return Err(format!("--chart \"{definition}\": {problem}."));
            }
            editing.put_keyed("charts", chart);
        }
    }
    if sections.contains(&"general") && !sets.is_empty() {
        console.info("Processing general settings...");
        for setting in sets {
            let (key, value) = setting.split_once('=').unwrap_or((setting.as_str(), ""));
            let Some(target) = parsers::target_key(key) else {
                console.warn(format!("  --set \"{key}\": not read by BaseCrud (no per-screen cache or pagination switch) — ignored."));
                continue;
            };
            if target != key {
                console.line(format!("  --set {key} → {target}"));
            }
            let value = if parsers::is_list_key(&target) { parsers::split_list(value) } else { parsers::cast_with_null(value) };
            parsers::data_set(&mut editing.config, &target, value);
        }
    }
    if sections.contains(&"permissions") && !permissions.is_empty() {
        console.info("Processing permissions...");
        for permission in permissions {
            let (action, value) = permission.split_once('=').unwrap_or((permission.as_str(), ""));
            let perms = editing.root().entry("permissions").or_insert_with(|| json!({}));
            if !perms.is_object() {
                *perms = json!({});
            }
            perms.as_object_mut().expect("objeto").insert(action.to_owned(), parsers::cast_with_null(value));
        }
    }
    print_summary(console, editing);
    Ok(())
}

/// Configures a screen from the CLI: declarative options, or the interactive wizard.
#[command("ptah:config")]
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
pub async fn config(
    /// The screen: the table, the key of a registered screen, or the PHP model (e.g. Product).
    model: String,
    /// Adds or updates a column: field:type:modifier:option=value.
    #[arg(long)]
    column: Vec<String>,
    /// Adds a row action: name:type:value:icon=...:color=...
    #[arg(long)]
    action: Vec<String>,
    /// Adds a filter: field:type:operator=...:label=...
    #[arg(long)]
    filter: Vec<String>,
    /// Adds a row style: field:condition:value:css.
    #[arg(long)]
    style: Vec<String>,
    /// Adds a JOIN: type:table:first=second:select=...
    #[arg(long)]
    join: Vec<String>,
    /// Adds or replaces a tab over the listing: key:label=Label:color=danger:where=field = value;other IN a,b.
    #[arg(long)]
    tab: Vec<String>,
    /// Adds or replaces a chart over the listing: key:type=breakdown:label=Label:group_by=field, or key:type=trend:aggregate=sum:field=total:group=month:days=365.
    #[arg(long)]
    chart: Vec<String>,
    /// Changes a general key: key=value.
    #[arg(long)]
    set: Vec<String>,
    /// Changes a permission: action=permission.
    #[arg(long)]
    permission: Vec<String>,
    /// Shows the current config.
    #[arg(long)]
    list: bool,
    /// Resets the config to the default (deletes the row; asks first).
    #[arg(long)]
    reset: bool,
    /// Imports the config from a JSON file.
    #[arg(long)]
    import: Option<String>,
    /// Exports the config to a JSON file.
    #[arg(long)]
    export: Option<String>,
    /// Without the wizard: only the options given.
    #[arg(long)]
    non_interactive: bool,
    /// The route of the config (empty: the global one).
    #[arg(long)]
    route: Option<String>,
    /// No effect (kept so that scripts do not break).
    #[arg(long)]
    force: bool,
    /// Shows what would change, without saving.
    #[arg(long)]
    dry_run: bool,
    /// Only these sections (comma or repeated): columns,actions,filters,styles,joins,tabs,charts,general,permissions.
    #[arg(long)]
    only: Vec<String>,
    /// Skips these sections.
    #[arg(long)]
    skip: Vec<String>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let Some(table) = resolve_table(&model).await? else {
        console.error(format!("Model '{model}' not found or is not a valid Eloquent model."));
        console.line("  (In Rust: the table, the key of a registered screen, or the PHP model whose table exists.)");
        return Ok(1);
    };
    if force {
        console.warn("--force has no effect: the command always merges into the existing config, and --reset always asks.");
    }
    let sections = match sections(&only, &skip) {
        Ok(s) => s,
        Err(e) => {
            console.error(e);
            return Ok(1);
        }
    };
    let route = route.unwrap_or_default();

    if list {
        let config = load(&table, &route).await?;
        table::format(console, &config, &table);
        return Ok(0);
    }
    if reset {
        let scope = if route.is_empty() { "global config".to_owned() } else { format!("route '{route}'") };
        if !console.confirm(format!("Are you sure you want to reset configuration for {table} ({scope})?")).default(false).await? {
            console.info("Reset cancelled.");
            return Ok(0);
        }
        crud_store::delete(&table, &route).await?;
        console.info("✓ Configuration reset successfully!");
        return Ok(0);
    }
    if let Some(file) = import {
        return import_file(console, &table, &file, route).await;
    }
    if let Some(file) = export {
        let config = load(&table, &route).await?;
        std::fs::write(&file, super::pretty(&config))?;
        console.info(format!("✓ Configuration exported successfully to {file}"));
        return Ok(0);
    }

    let mut editing = Editing::new(load(&table, &route).await?);
    let has_options = !(column.is_empty() && action.is_empty() && filter.is_empty() && style.is_empty() && join.is_empty() && tab.is_empty() && chart.is_empty() && set.is_empty() && permission.is_empty());
    if non_interactive || has_options {
        console.info(format!("Processing declarative configuration for {table}..."));
        if let Err(e) = declarative(console, &mut editing, &sections, &column, &action, &filter, &style, &join, &tab, &chart, &set, &permission) {
            console.error(e);
            return Ok(1);
        }
    } else {
        console.info(format!("Starting interactive configuration wizard for {table}..."));
        wizard::run(console, &mut editing, &table, &sections).await?;
        print_summary(console, &editing);
    }

    if dry_run {
        console.warn("Dry-run mode: No changes were saved.");
        return Ok(0);
    }
    if !save(console, &table, &editing.config, &route).await? {
        return Ok(1);
    }
    console.info("✓ Configuration saved successfully!");
    Ok(0)
}

/// `--import`: a config pura ou o envelope `{model, route, config}` do `export-all`.
async fn import_file(console: &mut Console, table: &str, file: &str, route: String) -> laravel::Result<u8> {
    let Ok(text) = std::fs::read_to_string(file) else {
        console.error(format!("File not found: {file}"));
        return Ok(1);
    };
    let mut config: Value = match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(v) => v,
        Err(e) => {
            console.error(format!("Invalid JSON file: {e}"));
            return Ok(1);
        }
    };
    if !config.is_object() {
        console.error("The file does not hold a configuration object.");
        return Ok(1);
    }
    let mut route = route;
    if config.get("config").is_some_and(Value::is_object) && (config.get("model").is_some() || config.get("route").is_some()) && config.get("cols").is_none() {
        let envelope_table = match config.get("table").and_then(Value::as_str) {
            Some(t) if !t.is_empty() => Some(t.to_owned()),
            _ => match config.get("model").and_then(Value::as_str) {
                Some(m) => resolve_table(m).await?.or_else(|| Some(super::table_from_model(m))),
                None => None,
            },
        };
        if let Some(other) = envelope_table.filter(|t| t != table) {
            let named = config.get("model").and_then(Value::as_str).unwrap_or(&other).to_owned();
            console.error(format!("This export is for {named}, not {table}. Use ptah:config:import-all, or the right model."));
            return Ok(1);
        }
        if route.is_empty()
            && let Some(r) = config.get("route").and_then(Value::as_str)
        {
            route = r.to_owned();
        }
        config = config["config"].take();
    }
    if config.get("cols").is_none() {
        console.warn("This configuration has no \"cols\": the screen will show no columns.");
    }
    if !save(console, table, &config, &route).await? {
        return Ok(1);
    }
    console.info(format!("✓ Configuration imported successfully from {file}"));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secoes() {
        assert_eq!(sections(&["columns,actions".into()], &[]).unwrap(), vec!["columns", "actions"]);
        assert_eq!(sections(&[], &["general".into(), "permissions".into()]).unwrap().len(), 7);
        assert!(sections(&["bogus".into()], &[]).unwrap_err().starts_with("Unknown section(s): bogus."));
    }

    #[test]
    fn upsert_mescla_so_o_explicito_e_move_o_totalizador() {
        let mut e = Editing::new(json!({"cols": [{"colsNomeFisico": "status", "colsNomeLogico": "Situação do pedido", "colsTipo": "text"}]}));
        let p = parsers::parse_column("status:select:options=a:A");
        assert_eq!(e.upsert_column(p.column, Some(&p.explicit), &p.unknown), "updated");
        let col = &e.config["cols"][0];
        assert_eq!(col["colsNomeLogico"], "Situação do pedido", "o rotulo do editor sobrevive");
        assert_eq!(col["colsTipo"], "select");
        let p = parsers::parse_column("total:number:totalizer=SUM:sortable=true");
        assert_eq!(e.upsert_column(p.column, Some(&p.explicit), &p.unknown), "added");
        assert_eq!(e.config["totalizadores"], json!({"enabled": true, "columns": [{"field": "total", "aggregate": "sum"}]}));
        assert!(e.config["cols"][1].get("totalizadorType").is_none());
        assert!(e.warnings[0].contains("did you mean `:sortable`"));
        let a = parsers::parse_action("Ver:link:/x/%id%").unwrap();
        assert_eq!(e.upsert_action(&a), "added");
        assert_eq!(e.upsert_action(&a), "updated");
        assert_eq!(e.summary(), [3, 1, 0, 0, 0]);
    }

    #[test]
    fn upsert_aplica_o_modificador_que_diz_um_padrao() {
        let mut e = Editing::new(json!({"cols": [{"colsNomeFisico": "status", "colsTipo": "text", "colsAlign": "text-end", "colsRequired": true, "colsIsFilterable": false, "colsVisibleList": false}]}));
        let p = parsers::parse_column("status:text:nullable:filterable:align=text-start");
        assert_eq!(e.upsert_column(p.column, Some(&p.explicit), &p.unknown), "updated");
        let expected = json!({"colsNomeFisico": "status", "colsTipo": "text", "colsAlign": "text-start", "colsRequired": false, "colsIsFilterable": true, "colsVisibleList": false});
        assert_eq!(e.config["cols"][0], expected, "o que nao foi dito (colsVisibleList) fica");
    }

    #[test]
    fn upsert_de_opcoes_novas_nao_guarda_a_ordem_das_antigas() {
        let mut e = Editing::new(json!({"cols": [{"colsNomeFisico": "status", "colsTipo": "select", "colsSelect": {"Aberto": "open", "Fechado": "closed"}, "colsSelectOrder": ["closed", "open"]}]}));
        let p = parsers::parse_column("status:select:nullable");
        e.upsert_column(p.column, Some(&p.explicit), &p.unknown);
        assert_eq!(e.config["cols"][0]["colsSelectOrder"], json!(["closed", "open"]), "sem opcoes novas, a ordem fica");
        let p = parsers::parse_column("status:select:options=open:Aberto,late:Atrasado,closed:Fechado");
        e.upsert_column(p.column, Some(&p.explicit), &p.unknown);
        let kept = crud_store::keep_select_order(&e.config);
        assert_eq!(kept["cols"][0]["colsSelectOrder"], json!(["open", "late", "closed"]));
    }

    #[test]
    fn coluna_do_campo_id_nao_troca_uma_acao() {
        let mut e = Editing::new(json!({}));
        e.upsert_action(&parsers::parse_action("Ver:link:/x/%id%").unwrap());
        for expected in ["added", "updated"] {
            let p = parsers::parse_column("id:number:label=Codigo");
            assert_eq!(e.upsert_column(p.column, Some(&p.explicit), &p.unknown), expected);
        }
        assert_eq!(e.summary(), [2, 1, 0, 0, 0]);
        assert_eq!((e.config["cols"][0]["colsNomeLogico"].as_str(), e.config["cols"][1]["colsTipo"].as_str()), (Some("Ver"), Some("number")));
    }
}
