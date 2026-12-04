//! O menu pessoal (Support/PersonalMenu do ptah PHP, 1.65.0): cada usuario
//! ordena o seu menu, fixa favoritos e cria pastas, numa camada sobre o menu
//! que todos veem, gravada em `user_preferences` na chave `menu.personal`.
//!
//! A camada nunca copia o menu, so guarda o que difere dele:
//!
//! - `order`: chave do pai => as chaves dos filhos na ordem da pessoa (`_root`
//!   e o nivel de cima). So entre irmaos: um item nunca sai do seu grupo.
//! - `favorites`: `l:<chave>` (um link) ou `f:<pasta>` (uma pasta), em ordem.
//! - `folders`: id da pasta => `{name, items: [chaves de links]}`.
//!
//! As chaves dos nos sao as do PHP (`m<id>` | `u:<url>` | `g:<rotulo>`): uma
//! camada salva num lado vale no outro. Aplicar a camada nunca acrescenta
//! nada: uma chave que o menu nao tem mais e ignorada, e o que o menu ganhou
//! depois vem depois da ordem salva, onde estaria por padrao.

use std::collections::{HashMap, HashSet};

use laravel::cache;
use laravel::db::{self, Values, col};
use laravel::time::ToSpan;
use serde_json::{Map, Value, json};

use crate::auth::store::{db_key, id_tag};
use crate::menu::{children_of, label_of, switched_off};
use crate::row::JsonRow;

/// A chave em `user_preferences`.
pub const PREFERENCE: &str = "menu.personal";
/// O pai do nivel de cima.
pub const ROOT: &str = "_root";

const MAX_FAVORITES: usize = 40;
const MAX_FOLDERS: usize = 12;
const MAX_FOLDER_NAME: usize = 40;

/// A camada de um usuario, ja no formato conferido.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layer {
    /// Na ordem em que chegou (um mapa JSON).
    pub order: Vec<(String, Vec<String>)>,
    pub favorites: Vec<String>,
    pub folders: Vec<(String, Folder)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Folder {
    pub name: String,
    pub items: Vec<String>,
}

impl Layer {
    pub fn is_empty(&self) -> bool {
        self.order.is_empty() && self.favorites.is_empty() && self.folders.is_empty()
    }

    fn order_of(&self, parent: &str) -> &[String] {
        self.order.iter().find(|(p, _)| p == parent).map_or(&[], |(_, keys)| keys.as_slice())
    }

    fn folder(&self, id: &str) -> Option<&Folder> {
        self.folders.iter().find(|(f, _)| f == id).map(|(_, folder)| folder)
    }

    /// O JSON que vai para o banco e para o cliente (types.ts: PersonalLayer).
    pub fn to_json(&self) -> Value {
        let order: Map<String, Value> = self.order.iter().map(|(p, keys)| (p.clone(), json!(keys))).collect();
        let folders: Map<String, Value> =
            self.folders.iter().map(|(id, f)| (id.clone(), json!({ "name": f.name, "items": f.items }))).collect();
        json!({ "order": order, "favorites": self.favorites, "folders": folders })
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
}

/// O que saiu do banco, no formato da camada (foi conferido ao salvar) — `PersonalMenu::shape`.
pub fn shape(raw: &Value) -> Layer {
    let mut layer = Layer::default();
    if let Some(order) = raw.get("order").and_then(Value::as_object) {
        for (parent, keys) in order {
            if keys.is_array() {
                layer.order.push((parent.clone(), strings(Some(keys))));
            }
        }
    }
    if let Some(folders) = raw.get("folders").and_then(Value::as_object) {
        for (id, folder) in folders {
            if folder.is_object() {
                let name = match folder.get("name") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    _ => String::new(),
                };
                layer.folders.push((id.clone(), Folder { name, items: strings(folder.get("items")) }));
            }
        }
    }
    layer.favorites = strings(raw.get("favorites"));
    layer
}

/// A chave que nomeia um no na camada: o id do banco, senao a URL, senao (um grupo do driver config) o rotulo.
pub fn key(node: &Value) -> String {
    match node.get("id") {
        Some(Value::Number(n)) if n.is_i64() || n.is_u64() => return format!("m{n}"),
        Some(Value::String(s)) if !s.is_empty() => return format!("m{s}"),
        _ => {}
    }
    let url = node.get("url").and_then(Value::as_str).unwrap_or_default().trim();
    if !url.is_empty() && url != "#" {
        return format!("u:{url}");
    }
    format!("g:{}", label_of(node))
}

/// Carimba cada no com a sua chave (`ptah_key`), o que o cliente manda de volta.
pub fn keyed(nodes: &[Value]) -> Vec<Value> {
    nodes
        .iter()
        .filter_map(|node| {
            let mut object = node.as_object()?.clone();
            object.insert("ptah_key".into(), json!(key(node)));
            object.insert("children".into(), Value::Array(keyed(children_of(node))));
            Some(Value::Object(object))
        })
        .collect()
}

fn key_of(node: &Value) -> String {
    node.get("ptah_key").and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn siblings(nodes: &[Value], parent: &str, out: &mut Vec<(String, Vec<String>)>) {
    out.push((parent.to_owned(), nodes.iter().map(key_of).collect()));
    for node in nodes {
        let children = children_of(node);
        if !children.is_empty() {
            siblings(children, &key_of(node), out);
        }
    }
}

/// Todo link (um no com URL e sem filhos), por chave, sem os desligados (`PersonalMenu::links`).
pub fn links(nodes: &[Value]) -> HashMap<String, Value> {
    let mut out = HashMap::new();
    collect_links(nodes, &mut out);
    out
}

fn collect_links(nodes: &[Value], out: &mut HashMap<String, Value>) {
    for node in nodes {
        if switched_off(node) {
            continue;
        }
        let children = children_of(node);
        if !children.is_empty() {
            collect_links(children, out);
            continue;
        }
        let url = node.get("url").and_then(Value::as_str).unwrap_or_default().trim();
        if !url.is_empty() && url != "#" {
            // O primeiro com a chave fica (o `+=` do PHP).
            out.entry(key_of(node)).or_insert_with(|| node.clone());
        }
    }
}

fn reorder(mut nodes: Vec<Value>, parent: &str, layer: &Layer) -> Vec<Value> {
    for node in &mut nodes {
        if !children_of(node).is_empty() {
            let children = children_of(node).to_vec();
            let me = key_of(node);
            if let Some(object) = node.as_object_mut() {
                object.insert("children".into(), Value::Array(reorder(children, &me, layer)));
            }
        }
    }
    let mine = layer.order_of(parent);
    if mine.is_empty() {
        return nodes;
    }
    let mut ranked: Vec<(usize, usize, Value)> = nodes
        .into_iter()
        .enumerate()
        .map(|(pos, node)| {
            let rank = mine.iter().position(|k| *k == key_of(&node)).unwrap_or(mine.len() + pos);
            (rank, pos, node)
        })
        .collect();
    ranked.sort_by_key(|(rank, pos, _)| (*rank, *pos));
    ranked.into_iter().map(|(_, _, node)| node).collect()
}

/// A arvore na ordem do usuario e os favoritos resolvidos em nos (`PersonalMenu::apply`).
pub fn apply(tree: &[Value], layer: &Layer) -> (Vec<Value>, Vec<Value>) {
    let tree = keyed(tree);
    if layer.is_empty() {
        return (tree, Vec::new());
    }
    let tree = reorder(tree, ROOT, layer);
    let links = links(&tree);

    let mut favorites = Vec::new();
    for entry in &layer.favorites {
        if let Some(link) = entry.strip_prefix("l:") {
            if let Some(node) = links.get(link) {
                favorites.push(json!({ "type": "link", "key": key_of(node), "node": node }));
            }
            continue;
        }
        let id = entry.get(2..).unwrap_or_default();
        let Some(folder) = layer.folder(id) else { continue };
        let items: Vec<Value> = folder.items.iter().filter_map(|k| links.get(k).cloned()).collect();
        favorites.push(json!({ "type": "folder", "key": id, "name": folder.name, "items": items }));
    }
    (tree, favorites)
}

fn folder_id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 24 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `strip_tags` do PHP: o que esta entre `<` e `>` sai.
fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut inside = false;
    for c in text.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out
}

fn unique(keys: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    keys.into_iter().filter(|k| seen.insert(k.clone())).collect()
}

/// A camada que o cliente mandou, conferida contra o menu que este usuario ve (`PersonalMenu::sanitize`).
pub fn sanitize(raw: &Value, tree: &[Value]) -> Layer {
    let tree = keyed(tree);
    let mut groups = Vec::new();
    siblings(&tree, ROOT, &mut groups);
    let links = links(&tree);
    let siblings_of = |parent: &str| groups.iter().find(|(p, _)| p == parent).map(|(_, keys)| keys);

    let mut layer = Layer::default();
    if let Some(order) = raw.get("order").and_then(Value::as_object) {
        for (parent, keys) in order {
            let (Some(known), Some(keys)) = (siblings_of(parent), keys.as_array()) else { continue };
            let keep = unique(keys.iter().filter_map(Value::as_str).filter(|k| known.iter().any(|s| s == k)).map(str::to_owned));
            // A ordem padrao nao salva nada.
            if !keep.is_empty() && keep.as_slice() != &known[..keep.len()] {
                layer.order.push((parent.clone(), keep));
            }
        }
    }

    if let Some(folders) = raw.get("folders").and_then(Value::as_object) {
        for (id, folder) in folders {
            if layer.folders.len() >= MAX_FOLDERS || !folder_id_ok(id) || !folder.is_object() {
                continue;
            }
            let name = match folder.get("name") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => String::new(),
            };
            let name = strip_tags(&name).trim().to_owned();
            let name: String = if name.is_empty() { "Pasta".into() } else { name }.chars().take(MAX_FOLDER_NAME).collect();
            let items = unique(strings(folder.get("items")).into_iter().filter(|k| links.contains_key(k)));
            layer.folders.push((id.clone(), Folder { name, items: items.into_iter().take(MAX_FAVORITES).collect() }));
        }
    }

    let in_folders: HashSet<&String> = layer.folders.iter().flat_map(|(_, f)| f.items.iter()).collect();
    let mut favorites: Vec<String> = Vec::new();
    for entry in raw.get("favorites").and_then(Value::as_array).into_iter().flatten() {
        let Some(entry) = entry.as_str() else { continue };
        if favorites.len() >= MAX_FAVORITES + MAX_FOLDERS {
            continue;
        }
        let ok = match (entry.strip_prefix("l:"), entry.strip_prefix("f:")) {
            (Some(link), _) => links.contains_key(link) && !in_folders.contains(&link.to_owned()),
            (_, Some(folder)) => layer.folders.iter().any(|(id, _)| id == folder),
            _ => false,
        };
        if ok && !favorites.iter().any(|f| f == entry) {
            favorites.push(entry.to_owned());
        }
    }
    // Uma pasta que nao esta na lista nao aparece: so as listadas ficam.
    layer.folders.retain(|(id, _)| favorites.iter().any(|f| *f == format!("f:{id}")));
    layer.favorites = favorites;
    layer
}

// ── Gravacao (user_preferences) ───────────────────────────────────────────

fn cache_key(user: &Value) -> String {
    format!("ptah_menu_personal_{}", id_tag(user))
}

/// A camada do usuario, do cache (uma hora) ou do banco. Sem a tabela, o menu padrao.
pub async fn load(user: &Value) -> laravel::Result<Layer> {
    let id = user.clone();
    let raw: Value = cache::remember(&cache_key(user), 1.hour(), async move || {
        let row = db::table("user_preferences")
            .select(["value"])
            .filter(col("user_id").eq(db_key(&id)) & col("key").eq(PREFERENCE))
            .first::<JsonRow>()
            .await;
        let value = match row {
            Ok(row) => row.and_then(|JsonRow(mut r)| r.remove("value")).unwrap_or(Value::Null),
            // Sem a tabela user_preferences ainda: o menu padrao.
            Err(_) => Value::Null,
        };
        // Um valor json gravado como texto (outra versao) tambem vale.
        Ok(match value {
            Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
            other => other,
        })
    })
    .await?;
    Ok(shape(&raw))
}

/// Grava a camada conferida; vazia, apaga a preferencia (volta ao menu padrao).
pub async fn save(user: &Value, raw: &Value, tree: &[Value]) -> laravel::Result<Layer> {
    let layer = sanitize(raw, tree);
    let mine = db::table("user_preferences").filter(col("user_id").eq(db_key(user)) & col("key").eq(PREFERENCE));
    if layer.is_empty() {
        mine.delete().await?;
    } else {
        let row = Values::new()
            .set("user_id", db_key(user))
            .set("key", PREFERENCE)
            .set("value", db::Value::json(layer.to_json()))
            .set("group", "menu")
            .set("created_at", db::raw!("CURRENT_TIMESTAMP"))
            .set("updated_at", db::raw!("CURRENT_TIMESTAMP"));
        db::table("user_preferences").upsert(row, ["user_id", "key"], ["value", "group", "updated_at"]).await?;
    }
    cache::forget(&cache_key(user)).await?;
    Ok(layer)
}

#[cfg(test)]
mod tests {
    //! Os casos de tests/Feature/Navbar/PersonalMenuTest.php do ptah PHP,
    //! sobre as funcoes puras (a gravacao e a rota estao no teste de API).
    use super::*;

    fn tree() -> Vec<Value> {
        vec![
            json!({"label": "Painel", "url": "/dashboard", "icon": "bx bx-home"}),
            json!({"label": "Financeiro", "icon": "bx bx-wallet", "type": "menuGroup", "children": [
                {"label": "Contas a pagar", "url": "/payable"},
                {"label": "Contas a receber", "url": "/receivable"},
                {"label": "Bancos", "url": "/bank"},
            ]}),
            json!({"label": "Vendas", "icon": "bx bx-cart", "type": "menuGroup", "children": [
                {"label": "Pedidos", "url": "/order"},
                {"label": "Comissões", "url": "/commission"},
            ]}),
        ]
    }

    fn labels(nodes: &[Value]) -> Vec<String> {
        nodes.iter().map(label_of).collect()
    }

    /// O que o PUT faz: confere e o que fica salvo e o que volta.
    fn saved(raw: Value, tree: &[Value]) -> Layer {
        // Gravado e lido de novo (o JSON do banco).
        shape(&sanitize(&raw, tree).to_json())
    }

    #[test]
    fn sem_camada_o_menu_e_o_padrao_e_nada_e_salvo() {
        let (mine, favorites) = apply(&tree(), &Layer::default());
        assert_eq!(labels(&mine), ["Painel", "Financeiro", "Vendas"]);
        assert!(favorites.is_empty());
        assert_eq!(mine[1]["children"][0]["ptah_key"], "u:/payable");
        assert_eq!(mine[1]["ptah_key"], "g:Financeiro");
        // A ordem padrao enviada nao salva nada.
        assert!(sanitize(&json!({"order": {"_root": ["u:/dashboard", "g:Financeiro"]}}), &tree()).is_empty());
    }

    #[test]
    fn a_ordem_salva_reordena_irmaos_e_favoritos_e_pastas_vem_resolvidos() {
        let layer = saved(
            json!({
                "order": {"_root": ["g:Vendas", "g:Financeiro", "u:/dashboard"], "g:Financeiro": ["u:/bank", "u:/payable"]},
                "favorites": ["l:u:/order", "f:p1"],
                "folders": {"p1": {"name": "Fechamento", "items": ["u:/payable", "u:/receivable"]}},
            }),
            &tree(),
        );
        assert_eq!(layer.favorites, ["l:u:/order", "f:p1"]);

        let (mine, favorites) = apply(&tree(), &layer);
        assert_eq!(labels(&mine), ["Vendas", "Financeiro", "Painel"]);
        // Receber nao estava na ordem salva: vem depois, onde estava.
        assert_eq!(labels(children_of(&mine[1])), ["Bancos", "Contas a pagar", "Contas a receber"]);
        assert_eq!(favorites[0]["type"], "link");
        assert_eq!(favorites[0]["node"]["label"], "Pedidos");
        assert_eq!(favorites[1]["name"], "Fechamento");
        assert_eq!(labels(favorites[1]["items"].as_array().unwrap()), ["Contas a pagar", "Contas a receber"]);
    }

    #[test]
    fn um_item_nunca_sai_do_seu_grupo_e_chaves_desconhecidas_caem() {
        let layer = sanitize(
            &json!({
                "order": {"g:Financeiro": ["u:/order", "u:/bank"], "g:Nada": ["u:/x"]},
                "favorites": ["l:u:/nao-existe", "l:javascript:alert(1)", "f:missing", "x:bad"],
                "folders": {"../evil": {"name": "x", "items": []}},
            }),
            &tree(),
        );
        assert_eq!(layer.order, [("g:Financeiro".to_owned(), vec!["u:/bank".to_owned()])]);
        assert!(layer.favorites.is_empty());
        assert!(layer.folders.is_empty());
        assert_eq!(layer.to_json()["order"], json!({"g:Financeiro": ["u:/bank"]}));
    }

    #[test]
    fn camada_vazia_e_vazia() {
        assert!(sanitize(&json!({}), &tree()).is_empty());
        assert!(sanitize(&json!([]), &tree()).is_empty());
        assert!(!sanitize(&json!({"favorites": ["l:u:/order"]}), &tree()).is_empty());
    }

    #[test]
    fn nome_da_pasta_e_texto_puro_e_curto() {
        let layer = sanitize(
            &json!({"favorites": ["f:p1"], "folders": {"p1": {"name": format!("<b>{}</b>", "a".repeat(80)), "items": ["u:/order"]}}}),
            &tree(),
        );
        assert_eq!(layer.folders[0].1.name, "a".repeat(40));
        let blank = sanitize(&json!({"favorites": ["f:p2"], "folders": {"p2": {"name": "  ", "items": []}}}), &tree());
        assert_eq!(blank.folders[0].1.name, "Pasta");
    }

    #[test]
    fn limites_de_favoritos_e_pastas() {
        let folders: Map<String, Value> = (0..20).map(|i| (format!("p{i:02}"), json!({"name": "P", "items": []}))).collect();
        let favorites: Vec<String> = (0..20).map(|i| format!("f:p{i:02}")).collect();
        let layer = sanitize(&json!({"favorites": favorites, "folders": folders}), &tree());
        assert_eq!(layer.folders.len(), 12);
        assert_eq!(layer.favorites.len(), 12);
        // Um link que ja esta numa pasta nao e favorito solto.
        let layer = sanitize(&json!({"favorites": ["l:u:/order", "f:p1"], "folders": {"p1": {"items": ["u:/order", "u:/order"]}}}), &tree());
        assert_eq!(layer.favorites, ["f:p1"]);
        assert_eq!(layer.folders[0].1.items, ["u:/order"]);
    }

    #[test]
    fn o_que_o_admin_tira_some_e_o_que_acrescenta_vem_depois_da_ordem_salva() {
        let layer = saved(json!({"order": {"g:Vendas": ["u:/commission", "u:/order"]}, "favorites": ["l:u:/commission"]}), &tree());

        let mut changed = tree();
        changed[2]["children"] = json!([{"label": "Pedidos", "url": "/order"}, {"label": "Metas", "url": "/goal"}]);
        let (mine, favorites) = apply(&changed, &layer);
        assert_eq!(labels(children_of(&mine[2])), ["Pedidos", "Metas"]);
        assert!(favorites.is_empty(), "Um favorito que o menu nao tem mais cai.");

        // Desligado no admin: nao e link (nem favorito).
        let mut off = tree();
        off[2]["children"][0]["is_active"] = json!(false);
        let (_, favorites) = apply(&off, &saved(json!({"favorites": ["l:u:/order"]}), &tree()));
        assert!(favorites.is_empty());
    }

    #[test]
    fn chaves_do_php_id_url_e_rotulo() {
        assert_eq!(key(&json!({"id": 7, "url": "/x"})), "m7");
        assert_eq!(key(&json!({"id": null, "url": " /x "})), "u:/x");
        assert_eq!(key(&json!({"id": "", "url": "#", "text": "Grupo"})), "g:Grupo");
        // Uma camada gravada pelo ptah PHP (mapas vazios como lista) e lida igual.
        let php = shape(&json!({"order": [], "favorites": ["l:m7"], "folders": []}));
        assert_eq!(php.favorites, ["l:m7"]);
        assert!(php.order.is_empty() && php.folders.is_empty());
    }
}
