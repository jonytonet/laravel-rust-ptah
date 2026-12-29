//! O menu da sidebar (Support/MenuResolver, Services/Menu/MenuService e
//! Models/Menu do ptah PHP): a arvore que todo mundo ve, a lista plana de
//! links da busca "ir para uma tela" e o item ativo pelo caminho pedido.
//!
//! Duas fontes, escolhidas por `PTAH_MENU_DRIVER`:
//!
//! - `config` (padrao): os itens que o app declara no provider
//!   (`.menu(ptah::MenuItem::link("Painel", "/dashboard"))`) e, depois deles,
//!   as telas registradas que tem pagina e que nenhum item declarado ja aponta.
//! - `database`: a tabela `menus`, o mesmo esquema do ptah PHP (os dados vao
//!   de um para o outro sem conversao), com cache e `max_depth`.
//!
//! Os nos tem o formato do PHP (`label`, `text`, `url`, `icon`, `type`,
//! `target`, `match`, `children`): e o que o `PtahLayout` do @ptah-ui/kit desenha.

use std::collections::HashSet;
use std::sync::OnceLock;

use laravel::cache;
use laravel::config::Section;
use laravel::db::{self, col};
use laravel::prelude::*;
use laravel::time::ToSpan;
use serde_json::{Map, Value, json};

use crate::gate::{self, Action};
use crate::row::JsonRow;
use crate::screens::{self, Screen};

/// A chave do cache da arvore do driver `database` (a mesma do ptah PHP).
pub const CACHE_KEY: &str = "ptah_menu_tree";

/// As chaves `ptah.menu.*` e `ptah.forge.sidebar_jump*` do ptah PHP.
#[derive(Debug, Clone, Section)]
pub struct MenuConfig {
    /// `config` (itens do provider + telas) ou `database` (tabela `menus`).
    #[env("PTAH_MENU_DRIVER", default = "config")]
    pub driver: String,
    /// Guarda a arvore do driver `database` no cache.
    #[env("PTAH_MENU_CACHE", default = true)]
    pub cache: bool,
    /// Por quanto tempo (segundos).
    #[env("PTAH_MENU_CACHE_TTL", default = 300)]
    pub cache_ttl: u64,
    /// Quantos niveis a arvore do banco desce.
    #[env("PTAH_MENU_MAX_DEPTH", default = 4)]
    pub max_depth: u64,
    /// O menu pessoal (cada usuario ordena o seu, favoritos, pastas). Desligado ate o projeto ligar.
    #[env("PTAH_MENU_PERSONAL", default = false)]
    pub personal: bool,
    /// O campo "ir para uma tela" da sidebar.
    #[env("PTAH_SIDEBAR_JUMP", default = true)]
    pub jump: bool,
    /// Com quantos links o campo aparece (ou assim que um link estiver dentro de um grupo).
    #[env("PTAH_SIDEBAR_JUMP_MIN", default = 8)]
    pub jump_min: u64,
    /// A busca da barra do topo (Ctrl+K): os links do menu e os registros das telas com
    /// `.global_search()`.
    #[env("PTAH_GLOBAL_SEARCH", default = false)]
    pub global_search: bool,
}

impl MenuConfig {
    /// Os padroes do ptah PHP (para os testes e para antes do config existir).
    pub fn defaults() -> Self {
        Self { driver: "config".into(), cache: true, cache_ttl: 300, max_depth: 4, personal: false, jump: true, jump_min: 8, global_search: false }
    }
}

pub(crate) fn settings() -> MenuConfig {
    laravel::config().section::<MenuConfig>().clone()
}

/// O modulo de menu (`ptah.modules.menu`, `PTAH_MODULE_MENU`): a tabela `menus`, o admin
/// (`/ptah-menu`) e o `ptah:menu-sync`. O driver `database` tambem o liga (existia antes do modulo).
pub(crate) fn module_on() -> bool {
    crate::modules::current().menu || settings().driver == "database"
}

/// Um item do menu declarado no provider: um link ou um grupo com filhos.
///
/// ```ignore
/// ptah::PtahServiceProvider::new()
///     .menu(ptah::MenuItem::link("Painel", "/dashboard").icon("bx bx-home"))
///     .menu(
///         ptah::MenuItem::group("Cadastros")
///             .icon("bx bx-folder")
///             .child(ptah::MenuItem::link("Clientes", "/customers"))
///             .child(ptah::MenuItem::link("Fornecedores", "/fornecedores")),
///     )
/// ```
#[derive(Debug, Clone)]
pub struct MenuItem {
    label: String,
    url: Option<String>,
    icon: Option<String>,
    target: Option<String>,
    matches: Option<String>,
    group: bool,
    children: Vec<MenuItem>,
}

impl MenuItem {
    /// Um link (`menuLink`).
    pub fn link(label: impl Into<String>, url: impl Into<String>) -> Self {
        Self { label: label.into(), url: Some(url.into()), icon: None, target: None, matches: None, group: false, children: Vec::new() }
    }

    /// Um grupo (`menuGroup`): sem URL, abre e fecha os filhos.
    pub fn group(label: impl Into<String>) -> Self {
        Self { label: label.into(), url: None, icon: None, target: None, matches: None, group: true, children: Vec::new() }
    }

    /// A classe do icone (Boxicons `bx bx-home`, FontAwesome `fas fa-home`).
    #[must_use]
    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Abre numa aba nova (`target="_blank"`).
    #[must_use]
    pub fn new_tab(mut self) -> Self {
        self.target = Some("_blank".into());
        self
    }

    /// O padrao de caminho que marca o item ativo (`relatorios/*`); sem ele, a propria URL e o que esta abaixo dela.
    #[must_use]
    pub fn matches(mut self, pattern: impl Into<String>) -> Self {
        self.matches = Some(pattern.into());
        self
    }

    #[must_use]
    pub fn child(mut self, item: MenuItem) -> Self {
        self.children.push(item);
        self
    }

    #[must_use]
    pub fn children(mut self, items: impl IntoIterator<Item = MenuItem>) -> Self {
        self.children.extend(items);
        self
    }

    /// O no no formato do driver `config` do ptah PHP.
    pub(crate) fn node(&self) -> Value {
        let mut node = Map::new();
        node.insert("label".into(), json!(self.label));
        node.insert("text".into(), json!(self.label));
        if let Some(url) = &self.url {
            node.insert("url".into(), json!(url));
        }
        node.insert("icon".into(), json!(self.icon.clone().unwrap_or_else(|| "bx bx-circle".into())));
        node.insert("type".into(), json!(if self.group { "menuGroup" } else { "menuLink" }));
        node.insert("target".into(), json!(self.target.clone().unwrap_or_else(|| "_self".into())));
        if let Some(pattern) = &self.matches {
            node.insert("match".into(), json!(pattern));
        }
        node.insert("children".into(), Value::Array(self.children.iter().map(MenuItem::node).collect()));
        Value::Object(node)
    }
}

static DECLARED: OnceLock<Vec<MenuItem>> = OnceLock::new();

pub(crate) fn set_declared(items: Vec<MenuItem>) {
    let _ = DECLARED.set(items);
}

pub(crate) fn declared() -> &'static [MenuItem] {
    DECLARED.get().map_or(&[], Vec::as_slice)
}

/// A arvore que o usuario desta requisicao ve (antes da camada pessoal).
pub(crate) async fn tree(request: &Request, settings: &MenuConfig) -> laravel::Result<Vec<Value>> {
    if settings.driver == "database" {
        return database_tree(settings).await;
    }

    // As telas que este usuario pode abrir (o gate de leitura de cada uma).
    let linked: Vec<Screen> = screens::all().into_iter().filter(|screen| screen.page.is_some() && screen.in_menu).collect();
    if crate::modules::current().enforced() {
        let configs: Vec<(String, String)> = linked.iter().map(|screen| (screen.table.clone(), screen.route())).collect();
        crate::crud_store::preload(&configs).await?;
    }
    let mut visible = Vec::new();
    for screen in linked {
        if gate::can(&screen, request, Action::Read).await? {
            visible.push(screen);
        }
    }
    let titles = titles(&visible).await?;
    Ok(config_tree(declared(), &visible, &titles))
}

/// Os itens declarados e, depois, cada tela com pagina que nenhum deles aponta.
pub(crate) fn config_tree(items: &[MenuItem], visible: &[Screen], titles: &Map<String, Value>) -> Vec<Value> {
    let mut tree: Vec<Value> = items.iter().map(MenuItem::node).collect();
    let mut linked = HashSet::new();
    collect_urls(&tree, &mut linked);

    for screen in visible {
        let Some(page) = &screen.page else { continue };
        if linked.contains(page.trim_end_matches('/')) {
            continue;
        }
        let label = screen
            .label
            .clone()
            .or_else(|| titles.get(&screen.table).and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_else(|| screen.key.clone());
        let mut item = MenuItem::link(label, page.clone());
        item.icon = Some(screen.icon.clone().unwrap_or_else(|| "bx bx-circle".into()));
        tree.push(item.node());
    }
    tree
}

fn collect_urls(nodes: &[Value], out: &mut HashSet<String>) {
    for node in nodes {
        if let Some(url) = node.get("url").and_then(Value::as_str) {
            out.insert(url.trim_end_matches('/').to_owned());
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            collect_urls(children, out);
        }
    }
}

/// O titulo de cada tela (o `displayName` da config salva), numa consulta so.
pub(crate) async fn titles(visible: &[Screen]) -> laravel::Result<Map<String, Value>> {
    let tables: Vec<String> = visible.iter().filter(|s| s.label.is_none()).map(|s| s.table.clone()).collect();
    let mut out = Map::new();
    if tables.is_empty() {
        return Ok(out);
    }
    let rows = db::table("crud_configs")
        .select(["model", "config"])
        .filter(col("model").is_in(&tables) & col("route").eq(""))
        .get::<JsonRow>()
        .await?;
    for JsonRow(row) in rows {
        let model = row.get("model").and_then(Value::as_str).unwrap_or_default().to_owned();
        let config = match row.get("config") {
            Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
            Some(other) => other.clone(),
            None => Value::Null,
        };
        if let Some(name) = config.get("displayName").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
            out.insert(model, json!(name));
        }
    }
    Ok(out)
}

/// A arvore da tabela `menus` (`Menu::getTreeForSidebar`), do cache quando ligado.
async fn database_tree(settings: &MenuConfig) -> laravel::Result<Vec<Value>> {
    let depth = settings.max_depth as usize;
    if !settings.cache {
        return Ok(nest(&menu_rows().await?, None, depth, 0));
    }
    cache::remember(CACHE_KEY, i64::try_from(settings.cache_ttl.max(1)).unwrap_or(300).seconds(), async || Ok(nest(&menu_rows().await?, None, depth, 0))).await
}

async fn menu_rows() -> laravel::Result<Vec<Value>> {
    let rows = db::table("menus")
        .filter(col("deleted_at").is_null() & col("is_active").eq(true))
        .order_by("link_order")
        .order_by("text")
        .get::<JsonRow>()
        .await?;
    Ok(rows.into_iter().map(|JsonRow(row)| Value::Object(row)).collect())
}

/// Esquece a arvore guardada do driver `database` (depois de mudar a tabela `menus` por fora).
pub async fn clear_cache() -> laravel::Result<()> {
    cache::forget(CACHE_KEY).await?;
    Ok(())
}

fn parent_of(row: &Value) -> Option<i64> {
    match row.get("parent_id") {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.parse().ok(),
        _ => None,
    }
}

fn id_of(row: &Value) -> Option<i64> {
    match row.get("id") {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.parse().ok(),
        _ => None,
    }
}

/// Monta a hierarquia ate `max_depth` (`Menu::nestItems`): `label` = `text` e o `match` pela URL.
pub(crate) fn nest(all: &[Value], parent: Option<i64>, max_depth: usize, depth: usize) -> Vec<Value> {
    if depth >= max_depth {
        return Vec::new();
    }
    all.iter()
        .filter(|row| parent_of(row) == parent)
        .map(|row| {
            let mut item = row.as_object().cloned().unwrap_or_default();
            item.insert("children".into(), Value::Array(nest(all, id_of(row), max_depth, depth + 1)));
            item.insert("label".into(), item.get("text").cloned().unwrap_or(Value::Null));
            let url = item.get("url").and_then(Value::as_str).unwrap_or_default().to_owned();
            item.insert("match".into(), if url.is_empty() { Value::Null } else { json!(url.trim_matches('/')) });
            // O que a sidebar nao usa e so iria na resposta.
            for field in ["deleted_at", "deleted_by", "created_by", "updated_by"] {
                item.remove(field);
            }
            Value::Object(item)
        })
        .collect()
}

// ── Links, busca e item ativo ────────────────────────────────────────────

/// O texto de um no (`label`, senao `text`).
pub(crate) fn label_of(node: &Value) -> String {
    node.get("label").and_then(Value::as_str).or_else(|| node.get("text").and_then(Value::as_str)).unwrap_or_default().trim().to_owned()
}

pub(crate) fn children_of(node: &Value) -> &[Value] {
    node.get("children").and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// Desligado no admin do menu (`is_active` falso ou 0).
pub(crate) fn switched_off(node: &Value) -> bool {
    matches!(node.get("is_active"), Some(Value::Bool(false))) || node.get("is_active").and_then(Value::as_i64) == Some(0)
}

/// Uma URL que nao executa nada ao ser seguida (Support/SafeUrl): relativa, ou http(s)/mailto/tel.
pub(crate) fn safe_url(url: &str) -> bool {
    let cleaned: String = url.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let cleaned = cleaned.trim_matches(|c: char| c <= ' ');
    let mut chars = cleaned.char_indices();
    let Some((_, first)) = chars.next() else { return true };
    if !first.is_ascii_alphabetic() {
        return true;
    }
    for (i, c) in chars {
        if c == ':' {
            let scheme = cleaned[..i].to_ascii_lowercase();
            return matches!(scheme.as_str(), "http" | "https" | "mailto" | "tel");
        }
        if !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')) {
            return true;
        }
    }
    true
}

/// Todo link alcancavel do menu, com a trilha ate ele (`MenuResolver::flatLinks`).
pub(crate) fn flat(nodes: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    walk(nodes, &[], &mut out);
    out
}

fn walk(nodes: &[Value], trail: &[String], out: &mut Vec<Value>) {
    for node in nodes {
        if !node.is_object() || switched_off(node) {
            continue;
        }
        let label = label_of(node);
        if label.is_empty() {
            continue;
        }
        let mut url = node.get("url").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
        if !safe_url(&url) {
            url.clear();
        }
        let group = node.get("type").and_then(Value::as_str) == Some("menuGroup");
        let mut here = trail.to_vec();
        here.push(label.clone());

        if !group && !url.is_empty() && url != "#" {
            out.push(json!({
                "label": label,
                "url": url,
                "icon": node.get("icon").and_then(Value::as_str).unwrap_or("bx bx-circle"),
                "target": node.get("target").and_then(Value::as_str).unwrap_or("_self"),
                "breadcrumb": here,
                "path": here.join(" > "),
                "search": fold(&here.join(" ")),
            }));
        }
        let children = children_of(node);
        if !children.is_empty() {
            walk(children, &here, out);
        }
    }
}

/// Minusculo e sem acento (`Str::lower(Str::ascii(..))`): "cotacao" acha "Cotação".
pub(crate) fn fold(value: &str) -> String {
    value
        .chars()
        .flat_map(|c| {
            let plain = match c {
                'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' | 'Á' | 'À' | 'Â' | 'Ã' | 'Ä' | 'Å' => "a",
                'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => "e",
                'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => "i",
                'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' => "o",
                'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => "u",
                'ç' | 'Ç' => "c",
                'ñ' | 'Ñ' => "n",
                'ý' | 'ÿ' | 'Ý' => "y",
                'æ' | 'Æ' => "ae",
                'ß' => "ss",
                _ => "",
            };
            if plain.is_empty() { c.to_lowercase().collect::<Vec<_>>() } else { plain.chars().collect() }
        })
        .collect()
}

/// `Str::is` sobre caminhos sem as barras das pontas: `*` vale qualquer coisa.
pub(crate) fn path_is(pattern: &str, path: &str) -> bool {
    let pattern = pattern.trim_matches('/');
    let path = path.trim_matches('/');
    if pattern == path {
        return true;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return false;
    }
    let mut rest = path;
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            let Some(after) = rest.strip_prefix(part) else { return false };
            rest = after;
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            let Some(at) = rest.find(part) else { return false };
            rest = &rest[at + part.len()..];
        }
    }
    true
}

/// O link e a pagina pedida (ou o que esta abaixo dela): o `match`, senao a URL sem as barras.
pub(crate) fn link_matches(node: &Value, path: &str) -> bool {
    let pattern = match node.get("match").and_then(Value::as_str) {
        Some(m) => m.trim_matches('/').to_owned(),
        None => {
            let url = node.get("url").and_then(Value::as_str).unwrap_or("#");
            // So o caminho de uma URL absoluta.
            let url = url.split_once("://").map_or(url, |(_, rest)| rest.find('/').map_or("", |i| &rest[i..]));
            url.split(['?', '#']).next().unwrap_or_default().trim_matches('/').to_owned()
        }
    };
    !pattern.is_empty() && (path_is(&pattern, path) || path_is(&format!("{pattern}/*"), path))
}

/// A pagina pedida esta em algum lugar abaixo deste item (`MenuResolver::isActiveBranch`)?
pub(crate) fn is_active_branch(node: &Value, path: &str) -> bool {
    children_of(node).iter().any(|child| child.is_object() && (link_matches(child, path) || is_active_branch(child, path)))
}

/// Marca `active` nos links da pagina pedida e nos grupos acima deles (o
/// cliente recalcula a cada troca de pagina; o servidor so acerta o primeiro quadro).
pub(crate) fn mark_active(nodes: &mut [Value], path: &str) {
    for node in nodes.iter_mut() {
        let Some(object) = node.as_object_mut() else { continue };
        if let Some(Value::Array(children)) = object.get_mut("children") {
            mark_active(children, path);
        }
        let snapshot = Value::Object(object.clone());
        let active = if children_of(&snapshot).is_empty() { link_matches(&snapshot, path) } else { is_active_branch(&snapshot, path) };
        if active {
            object.insert("active".into(), Value::Bool(true));
        }
    }
}

/// O campo "ir para uma tela": nunca com menos de 3 links; com muitos, ou assim que um estiver num grupo.
pub(crate) fn shows_jump(settings: &MenuConfig, flat: &[Value]) -> bool {
    let nested = flat.iter().any(|link| link.get("breadcrumb").and_then(Value::as_array).is_some_and(|b| b.len() > 1));
    settings.jump && flat.len() >= 3 && (flat.len() as u64 >= settings.jump_min.max(2) || nested)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(key: &str, page: &str) -> Screen {
        Screen::new(key, key).page(page)
    }

    #[test]
    fn driver_config_poe_os_itens_declarados_e_depois_as_telas() {
        let items = vec![
            MenuItem::link("Painel", "/dashboard").icon("bx bx-home"),
            MenuItem::group("Cadastros").child(MenuItem::link("Clientes", "/customers/")),
        ];
        let visible = vec![screen("customers", "/customers"), screen("products", "/products"), screen("suppliers", "/fornecedores").label("Fornecedores")];
        let titles: Map<String, Value> = [("products".to_owned(), json!("Produtos"))].into_iter().collect();
        let tree = config_tree(&items, &visible, &titles);

        let labels: Vec<String> = tree.iter().map(label_of).collect();
        // /customers ja esta no grupo: nao repete.
        assert_eq!(labels, ["Painel", "Cadastros", "Produtos", "Fornecedores"]);
        assert_eq!(tree[0]["icon"], "bx bx-home");
        assert_eq!(tree[1]["type"], "menuGroup");
        assert_eq!(tree[2]["url"], "/products");
        assert_eq!(tree[2]["type"], "menuLink");
        assert_eq!(tree[2]["icon"], "bx bx-circle");
    }

    #[test]
    fn driver_database_aninha_ate_max_depth_com_label_e_match() {
        let rows = vec![
            json!({"id": 1, "parent_id": null, "text": "Vendas", "url": null, "type": "menuGroup", "is_active": true}),
            json!({"id": 2, "parent_id": 1, "text": "Pedidos", "url": "/orders/", "type": "menuLink", "is_active": true}),
            json!({"id": 3, "parent_id": 2, "text": "Itens", "url": "/orders/items", "type": "menuLink", "is_active": true}),
            json!({"id": 4, "parent_id": null, "text": "Painel", "url": "/dashboard", "type": "menuLink", "is_active": true, "deleted_by": 9}),
        ];
        let tree = nest(&rows, None, 4, 0);
        assert_eq!(tree.len(), 2);
        assert_eq!(tree[0]["label"], "Vendas");
        assert_eq!(tree[0]["match"], Value::Null);
        assert_eq!(tree[0]["children"][0]["match"], "orders");
        assert_eq!(tree[0]["children"][0]["children"][0]["label"], "Itens");
        assert!(tree[1].get("deleted_by").is_none());

        let shallow = nest(&rows, None, 2, 0);
        assert_eq!(shallow[0]["children"][0]["children"], json!([]));
    }

    #[test]
    fn links_planos_com_trilha_busca_sem_acento_e_url_perigosa_fora() {
        let tree = vec![
            json!({"label": "Compras", "type": "menuGroup", "children": [
                {"label": "Cotação", "url": "/cotacao"},
                {"label": "Desligado", "url": "/off", "is_active": false},
                {"label": "Mau", "url": "javascript:alert(1)"},
            ]}),
            json!({"label": "Painel", "url": "/dashboard", "children": []}),
        ];
        let links = flat(&tree);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0]["path"], "Compras > Cotação");
        assert_eq!(links[0]["search"], "compras cotacao");
        assert_eq!(links[1]["breadcrumb"], json!(["Painel"]));

        assert!(safe_url("/x") && safe_url("https://a") && safe_url("pedidos") && safe_url("a/b:c"));
        assert!(!safe_url("javascript:alert(1)") && !safe_url(" java\tscript:x") && !safe_url("data:text/html,x"));
    }

    #[test]
    fn item_ativo_pelo_caminho_em_qualquer_nivel() {
        let mut tree = vec![
            json!({"label": "Vendas", "type": "menuGroup", "children": [
                {"label": "Sub", "type": "menuGroup", "children": [{"label": "Pedidos", "url": "/orders"}]},
            ]}),
            json!({"label": "Relatorios", "url": "/r", "match": "relatorios/*"}),
            json!({"label": "Painel", "url": "/dashboard"}),
        ];
        assert!(link_matches(&tree[0]["children"][0]["children"][0], "/orders/5/edit"));
        assert!(!link_matches(&tree[0]["children"][0]["children"][0], "/orders-old"));
        assert!(is_active_branch(&tree[0], "orders"));
        assert!(link_matches(&tree[1], "/relatorios/vendas"));

        mark_active(&mut tree, "/orders");
        assert_eq!(tree[0]["active"], true);
        assert_eq!(tree[0]["children"][0]["active"], true);
        assert_eq!(tree[0]["children"][0]["children"][0]["active"], true);
        assert!(tree[2].get("active").is_none());
    }

    #[test]
    fn campo_de_busca_pela_regra_da_sidebar() {
        let settings = MenuConfig::defaults();
        let links = |n: usize, nested: bool| -> Vec<Value> {
            (0..n).map(|i| json!({"breadcrumb": if nested && i == 0 { json!(["G", "x"]) } else { json!(["x"]) }})).collect()
        };
        assert!(!shows_jump(&settings, &links(2, true)));
        assert!(!shows_jump(&settings, &links(5, false)));
        assert!(shows_jump(&settings, &links(3, true)));
        assert!(shows_jump(&settings, &links(8, false)));
    }

    #[test]
    fn padrao_de_caminho() {
        assert!(path_is("products*", "/products/1"));
        assert!(path_is("a/*/c", "a/b/c"));
        assert!(!path_is("a/*/c", "a/b/d"));
        assert!(path_is("", ""));
        assert_eq!(fold("Ação Ñandu"), "acao nandu");
    }
}
