//! `ptah:map` (o MapCommand + ProjectMap do ptah PHP): o projeto inteiro, compacto, para o comeco
//! de uma sessao — as entidades (tabela, campos com tipo, alvos das FKs, relacoes), as telas
//! configuradas (rota, permissao, colunas, filtros), o menu do banco e os TODOs que os geradores
//! deixaram. Uma leitura em vez de abrir cada model, migration e config.
//!
//! No Rust as entidades sao os `#[model]` de `src/models` (o nome, a tabela do atributo ou a
//! convencao, as relacoes por atributo `#[belongs_to]`...) e os campos vem do banco vivo, como no
//! PHP; o alvo de uma FK vem da chave estrangeira de verdade (ou do `belongs_to`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use laravel::console::{Console, command};
use laravel::db::{self, col};
use serde_json::{Map, Value, json};

use super::{MANAGED, base_path, files_under, json_line, relative};
use crate::row::JsonRow;

const MAX_TODOS: usize = 30;

/// Um `#[model]` lido do codigo.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ModelDecl {
    /// `Product`, ou `catalog/Product` num modulo de `src/models/catalog`.
    pub class: String,
    pub name: String,
    pub table: String,
    /// (campo, tipo da relacao, model relacionado, chave estrangeira do belongs_to).
    pub relations: Vec<(String, String, String, Option<String>)>,
}

/// Os `#[model]` declarados num arquivo (o nome do struct, `#[model(table = "...")]`, as relacoes).
pub(crate) fn parse_models(code: &str, prefix: &str) -> Vec<ModelDecl> {
    let mut out = Vec::new();
    let lines: Vec<&str> = code.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        if !(line.starts_with("#[model") || line.starts_with("#[laravel::model")) {
            i += 1;
            continue;
        }
        let table_attr = attr_value(line, "table");
        // O struct depois dos atributos.
        let mut j = i + 1;
        while j < lines.len() && !lines[j].contains("struct ") {
            j += 1;
        }
        let Some(decl) = lines.get(j) else { break };
        let name: String = decl.split("struct ").nth(1).unwrap_or_default().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        if name.is_empty() {
            i = j + 1;
            continue;
        }
        let mut relations = Vec::new();
        let mut pending: Option<(String, Option<String>)> = None;
        let mut k = j + 1;
        while k < lines.len() {
            let field = lines[k].trim();
            if field.starts_with('}') {
                break;
            }
            if let Some(attr) = field.strip_prefix("#[") {
                let kind: String = attr.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                if ["belongs_to", "has_many", "has_one", "belongs_to_many", "morph_to", "morph_many", "morph_one", "has_many_through", "has_one_through"].contains(&kind.as_str()) {
                    pending = Some((kind, attr_value(field, "foreign_key")));
                }
            } else if let Some((kind, foreign)) = pending.take() {
                let rest = field.trim_start_matches("pub ").trim_start_matches("pub(crate) ");
                if let Some((fname, ty)) = rest.split_once(':') {
                    let related = ty.split('<').nth(1).map(|r| r.trim_end_matches([',', '>', ' ']).rsplit("::").next().unwrap_or_default().trim().to_owned()).unwrap_or_default();
                    let fname = fname.trim().to_owned();
                    let foreign = (kind == "belongs_to").then(|| foreign.unwrap_or_else(|| format!("{fname}_id")));
                    relations.push((fname, camel(&kind), related, foreign));
                }
            }
            k += 1;
        }
        let table = table_attr.unwrap_or_else(|| crate::relations::plural(&crate::relations::to_snake(&name)));
        let class = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        out.push(ModelDecl { class, name, table, relations });
        i = k + 1;
    }
    out
}

/// `belongs_to` → `belongsTo` (o nome do tipo da relacao no PHP).
fn camel(kind: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for c in kind.chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// `table = "people"` dentro de um atributo.
fn attr_value(line: &str, key: &str) -> Option<String> {
    let at = line.find(&format!("{key} ="))?;
    let rest = &line[at..];
    let start = rest.find('"')? + 1;
    let end = rest[start..].find('"')? + start;
    Some(rest[start..end].to_owned())
}

/// Os models de uma pasta (`src/models`, recursivo), ordenados pelo nome.
pub(crate) fn discover_models(dir: &Path) -> Vec<ModelDecl> {
    let mut out = Vec::new();
    for file in files_under(dir, "rs") {
        let prefix = file.parent().and_then(|p| p.strip_prefix(dir).ok()).map(|p| p.display().to_string().replace('\\', "/")).unwrap_or_default();
        out.extend(parse_models(&std::fs::read_to_string(&file).unwrap_or_default(), &prefix));
    }
    out.sort_by(|a, b| a.class.cmp(&b.class));
    out
}

async fn entity(model: &ModelDecl, all: &[ModelDecl]) -> Value {
    let model_of = |table: &str| all.iter().find(|m| m.table == table).map_or_else(|| crate::config_cli::model_from_table(table), |m| m.name.clone());
    let mut fk_targets: BTreeMap<String, String> = BTreeMap::new();
    for (_, kind, related, foreign) in &model.relations {
        if kind == "belongsTo"
            && let Some(f) = foreign
        {
            fk_targets.insert(f.clone(), related.clone());
        }
    }
    let (mut fields, mut managed, mut exists) = (Vec::new(), Vec::new(), false);
    if let Ok(columns) = super::table_columns(&model.table).await {
        exists = !columns.is_empty();
        if let Ok(fks) = super::foreign_keys(&model.table).await {
            for (column, ref_table, _) in fks {
                fk_targets.entry(column).or_insert_with(|| model_of(&ref_table));
            }
        }
        for c in &columns {
            if MANAGED.contains(&c.name.as_str()) {
                managed.push(c.name.clone());
                continue;
            }
            let target = fk_targets.get(&c.name).map(|t| format!("→{t}")).unwrap_or_default();
            fields.push(format!("{}:{}{}{target}", c.name, c.udt.to_lowercase(), if c.nullable { "?" } else { "" }));
        }
    }
    json!({
        "class": model.class,
        "table": model.table,
        "table_exists": exists,
        // A lixeira do ptah e a coluna `deleted_at` (no PHP, o trait SoftDeletes).
        "soft_deletes": managed.iter().any(|m| m == "deleted_at"),
        "fields": fields,
        "audit": managed.iter().any(|m| m != "id"),
        "relations": model.relations.iter().map(|(name, kind, related, _)| format!("{name}→{related} ({kind})")).collect::<Vec<_>>(),
    })
}

async fn screens() -> Vec<Value> {
    let mut out = Vec::new();
    let Ok(true) = crate::catalog::Catalog::default().has_table("crud_configs").await else { return out };
    let Ok(rows) = crate::crud_store::all().await else { return out };
    let mut configured: Vec<String> = Vec::new();
    for row in rows {
        let cols = row.config.get("cols").and_then(Value::as_array).map_or(0, Vec::len);
        let filters = row.config.get("customFilters").and_then(Value::as_array).map_or(0, Vec::len);
        let permission = row.config.get("permissions").and_then(|p| p.get("permissionIdentifier")).filter(|v| !v.is_null()).cloned().unwrap_or(Value::Null);
        // A tela do Rust que le esta config (a chave pode nao ser a tabela).
        let keys: Vec<String> = super::screens_for(&row.model).into_iter().map(|s| s.key).collect();
        configured.push(row.model.clone());
        out.push(json!({ "model": row.model, "route": row.route, "permission": permission, "cols": cols, "filters": filters, "screens": keys }));
    }
    // As telas registradas sem config salva (todas as colunas, como uma tela nova).
    for screen in crate::screens::all() {
        if !configured.contains(&screen.table) {
            out.push(json!({ "model": screen.table, "route": "", "permission": null, "cols": null, "filters": 0, "screens": [screen.key] }));
        }
    }
    out
}

/// O menu do banco como linhas "Grupo > Link (url)".
async fn menu() -> Vec<String> {
    let Ok(true) = crate::catalog::Catalog::default().has_table("menus").await else { return Vec::new() };
    let Ok(rows) = db::table("menus")
        .select(["id", "parent_id", "text", "url"])
        .filter(col("is_active").eq(true) & col("deleted_at").is_null())
        .order_by(col("link_order").asc())
        .order_by(col("id").asc())
        .get::<JsonRow>()
        .await
    else {
        return Vec::new();
    };
    let rows: Vec<Map<String, Value>> = rows.into_iter().map(|JsonRow(r)| r).collect();
    menu_lines(&rows)
}

pub(crate) fn menu_lines(rows: &[Map<String, Value>]) -> Vec<String> {
    let id = |r: &Map<String, Value>, k: &str| r.get(k).and_then(Value::as_i64).unwrap_or(0);
    let mut out = Vec::new();
    fn walk(rows: &[Map<String, Value>], parent: i64, prefix: &str, out: &mut Vec<String>, id: &dyn Fn(&Map<String, Value>, &str) -> i64, depth: usize) {
        if depth > 16 {
            return;
        }
        for item in rows.iter().filter(|r| id(r, "parent_id") == parent) {
            let label = format!("{prefix}{}", item.get("text").map(crate::config::scalar_text).unwrap_or_default());
            let me = id(item, "id");
            if rows.iter().any(|r| id(r, "parent_id") == me && me != 0) {
                walk(rows, me, &format!("{label} > "), out, id, depth + 1);
                continue;
            }
            let url = item.get("url").map(crate::config::scalar_text).filter(|u| !u.is_empty());
            out.push(match url {
                Some(u) => format!("{label} ({u})"),
                None => label,
            });
        }
    }
    walk(rows, 0, "", &mut out, &id, 0);
    out
}

/// As linhas `TODO:` do app (`src/`): o trabalho em aberto que os geradores deixaram.
pub(crate) fn todos(dir: &Path, base: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for file in files_under(dir, "rs") {
        for (i, line) in std::fs::read_to_string(&file).unwrap_or_default().lines().enumerate() {
            let Some(text) = todo_text(line) else { continue };
            out.push(format!("{}:{}  {text}", relative(&file, base), i + 1));
            if out.len() >= MAX_TODOS {
                out.push(format!("… (more — first {MAX_TODOS} shown)"));
                return out;
            }
        }
    }
    out
}

/// `(?://|#|\*)\s*TODO:?\s*(.+)$`.
fn todo_text(line: &str) -> Option<String> {
    for marker in ["//", "#", "*"] {
        let mut from = 0;
        while let Some(at) = line[from..].find(marker) {
            let rest = line[from + at + marker.len()..].trim_start_matches(['/', '!']).trim_start();
            if let Some(after) = rest.strip_prefix("TODO") {
                let text = after.trim_start_matches(':').trim();
                if !text.is_empty() {
                    return Some(text.to_owned());
                }
            }
            from += at + marker.len();
        }
    }
    None
}

pub(crate) async fn build(models_dir: &Path, base: &Path) -> Value {
    let models = discover_models(models_dir);
    let mut entities = Vec::new();
    for m in &models {
        entities.push(entity(m, &models).await);
    }
    json!({
        "entities": entities,
        "screens": screens().await,
        "menu": menu().await,
        "todos": todos(&base.join("src"), base),
        "plugins": crate::plugin::installed().iter().map(|p| {
            json!({"name": p.name, "items": p.items.iter().map(|(kind, names)| ((*kind).to_owned(), json!(names))).collect::<Map<String, Value>>()})
        }).collect::<Vec<_>>(),
    })
}

/// `ProjectMap::toText`.
pub(crate) fn to_text(map: &Value) -> String {
    let list = |k: &str| map.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let s = |v: &Value, k: &str| v.get(k).map(crate::config::scalar_text).unwrap_or_default();
    let strings = |v: &Value, k: &str| v.get(k).and_then(Value::as_array).map(|a| a.iter().map(crate::config::scalar_text).collect::<Vec<_>>()).unwrap_or_default();
    let mut lines = vec!["# Project map (ptah:map)".to_owned(), String::new()];
    let entities = list("entities");
    lines.push(format!("## Entities ({})", entities.len()));
    for e in &entities {
        let flags: Vec<&str> = [
            (!e["table_exists"].as_bool().unwrap_or(false)).then_some("NO TABLE"),
            e["soft_deletes"].as_bool().unwrap_or(false).then_some("soft"),
            e["audit"].as_bool().unwrap_or(false).then_some("audit"),
        ]
        .into_iter()
        .flatten()
        .collect();
        lines.push(format!("{}  {}{}", s(e, "class"), s(e, "table"), if flags.is_empty() { String::new() } else { format!("  [{}]", flags.join(",")) }));
        let fields = strings(e, "fields");
        if !fields.is_empty() {
            lines.push(format!("  {}", fields.join(" ")));
        }
        let relations = strings(e, "relations");
        if !relations.is_empty() {
            lines.push(format!("  rel: {}", relations.join(", ")));
        }
    }
    lines.push(String::new());
    let screens = list("screens");
    lines.push(format!("## Screens ({})", screens.len()));
    for sc in &screens {
        let route = s(sc, "route");
        let perm = sc.get("permission").filter(|p| !p.is_null()).map(crate::config::scalar_text).filter(|p| !p.is_empty()).unwrap_or_else(|| "(none)".into());
        let cols = if sc["cols"].is_null() { "(no saved config)".to_owned() } else { s(sc, "cols") };
        let keys = strings(sc, "screens");
        let model = s(sc, "model");
        let served = match keys.as_slice() {
            [] => "  screen=(none registered)".to_owned(),
            [only] if *only == model => String::new(),
            many => format!("  screen={}", many.join(",")),
        };
        lines.push(format!("{model}  route={}  perm={perm}  cols={cols}  filters={}{served}", if route.is_empty() { "(global)".to_owned() } else { route }, s(sc, "filters")));
    }
    let plugins = list("plugins");
    if !plugins.is_empty() {
        lines.push(String::new());
        lines.push(format!("## Plugins ({})", plugins.len()));
        for p in &plugins {
            let items = p["items"].as_object().into_iter().flatten().map(|(kind, names)| format!("  {kind}={}", names.as_array().into_iter().flatten().map(crate::config::scalar_text).collect::<Vec<_>>().join(",")));
            lines.push(format!("{}{}", s(p, "name"), items.collect::<String>()));
        }
    }
    let menu = strings(map, "menu");
    if !menu.is_empty() {
        lines.push(String::new());
        lines.push("## Menu".into());
        lines.extend(menu);
    }
    let todos = strings(map, "todos");
    if !todos.is_empty() {
        lines.push(String::new());
        lines.push("## Pending (TODO)".into());
        lines.extend(todos);
    }
    format!("{}\n", lines.join("\n"))
}

/// A compact map of the project: entities, fields, relations, screens, menu and pending TODOs.
#[command("ptah:map")]
pub async fn map(
    /// The folder of the models (default: src/models).
    #[arg(long)]
    models: Option<String>,
    /// JSON output.
    #[arg(long)]
    json: bool,
    /// Also saves the map in .ptah/map.md (for an agent to read later).
    #[arg(long)]
    write: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let base = base_path();
    let dir = models.map_or_else(|| base.join("src").join("models"), |m| if Path::new(&m).is_absolute() { PathBuf::from(m) } else { base.join(m) });
    let map = build(&dir, &base).await;
    if json {
        console.line(json_line(&map));
        return Ok(0);
    }
    let text = to_text(&map);
    console.line(text.trim_end_matches('\n'));
    if write {
        let path = base.join(".ptah").join("map.md");
        crate::forge::write(&path, &text)?;
        console.info("Written to .ptah/map.md");
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL: &str = r#"use laravel::model::model;

/// Tabela `products`.
#[model]
pub struct Product {
    pub id: i64,
    pub name: String,
    pub category_id: i64,
    #[belongs_to]
    pub category: BelongsTo<Category>,
    #[has_many(foreign_key = "product_id")]
    pub items: HasMany<crate::models::OrderItem>,
}

#[model(table = "people", connection = "x")]
pub struct Person {
    pub id: i64,
    #[belongs_to(foreign_key = "boss_code", owner_key = "code")]
    pub boss: BelongsTo<Person>,
}
"#;

    #[test]
    fn models_e_relacoes_pelo_codigo() {
        let models = parse_models(MODEL, "");
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].table, "products");
        assert_eq!(models[0].relations[0], ("category".into(), "belongsTo".into(), "Category".into(), Some("category_id".into())));
        assert_eq!(models[0].relations[1], ("items".into(), "hasMany".into(), "OrderItem".into(), None));
        assert_eq!(models[1].table, "people");
        assert_eq!(models[1].relations[0].3.as_deref(), Some("boss_code"));
        assert_eq!(parse_models(MODEL, "catalog")[0].class, "catalog/Product");
    }

    #[test]
    fn todos_e_menu() {
        assert_eq!(todo_text("    // TODO: validar o CPF").as_deref(), Some("validar o CPF"));
        assert_eq!(todo_text("/// TODO revisar").as_deref(), Some("revisar"));
        assert_eq!(todo_text("let todo = 1;"), None);
        let rows: Vec<Map<String, Value>> = [
            json!({"id": 1, "parent_id": null, "text": "Cadastros", "url": null}),
            json!({"id": 2, "parent_id": 1, "text": "Clientes", "url": "/customers"}),
            json!({"id": 3, "parent_id": null, "text": "Painel", "url": "/dashboard"}),
        ]
        .into_iter()
        .map(|v| v.as_object().cloned().unwrap())
        .collect();
        assert_eq!(menu_lines(&rows), ["Cadastros > Clientes (/customers)", "Painel (/dashboard)"]);
    }

    #[test]
    fn texto_do_mapa() {
        let map = json!({
            "entities": [{"class": "Product", "table": "products", "table_exists": true, "soft_deletes": true, "fields": ["name:varchar", "category_id:int8→Category"], "audit": true, "relations": ["category→Category (belongsTo)"]}],
            "screens": [{"model": "products", "route": "", "permission": "pageProduct", "cols": 3, "filters": 1, "screens": ["products"]}, {"model": "pets", "route": "", "permission": null, "cols": null, "filters": 0, "screens": ["animais"]}],
            "menu": ["Painel (/dashboard)"],
            "todos": [],
        });
        let text = to_text(&map);
        assert!(text.starts_with("# Project map (ptah:map)\n\n## Entities (1)\nProduct  products  [soft,audit]\n  name:varchar category_id:int8→Category\n  rel: category→Category (belongsTo)\n"), "{text}");
        assert!(text.contains("products  route=(global)  perm=pageProduct  cols=3  filters=1\n"));
        assert!(text.contains("pets  route=(global)  perm=(none)  cols=(no saved config)  filters=0  screen=animais\n"));
        assert!(text.ends_with("## Menu\nPainel (/dashboard)\n"));
    }
}
