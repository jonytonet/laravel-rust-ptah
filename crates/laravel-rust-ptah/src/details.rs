//! Master/detail (F4-A): as telas de detalhe de uma linha — o `masterDetail` da config, a
//! `CrudScreen::detailKey` + `CrudRuntimeResolver::detail` + `ExtrasApiController::details` do PHP.
//!
//! ```json
//! "masterDetail": [{ "model": "App\\Models\\TicketNote", "foreignKey": "ticket_id", "title": "Notas" }]
//! ```
//!
//! Uma tela de detalhe e a chave `{pai}..{id}.{indice}`: o cliente so nomeia a linha e o indice; a
//! definicao (a tabela, o filtro travado `foreignKey = id`) sai da config do PAI, no servidor, a cada
//! pedido. O pai e resolvido primeiro pela mesma porta (gate, RBAC, leitura: o 404/403 dele e o do
//! filho); a linha tem de estar no escopo dele (empresa, travas, lixeira so onde a tela a oferece).
//! A tela de detalhe e uma tela inteira (listagem, filtros, formulario, exportacao, kanban...), com
//! o filtro travado em toda consulta e em toda gravacao (`applyWriteScope`).
//!
//! No Rust nao ha classe de model: `model` vira a tabela por convencao (`App\Models\TicketNote` →
//! `ticket_notes`; a chave `table` da entrada, extensao do Rust, nomeia direto). O gate e os hooks
//! da tela de detalhe sao os da primeira tela registrada da mesma tabela (no PHP a tela aninhada nao
//! tem `authorize` proprio; o RBAC e o `permissionIdentifier` da config do filho valem nos dois).

use laravel::db::{Condition, col};
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::catalog::{Catalog, is_plain};
use crate::config::{ScreenConfig, scalar_text};
use crate::runtime::Runtime;
use crate::screens::{self, Screen};

/// Um detalhe de um detalhe de... — mais fundo que qualquer tela real aninha.
const MAX_DETAIL_DEPTH: usize = 4;

/// `{pai}..{id}.{indice}`: so numeros canonicos (uma chave por filho); o pai pode ser outra chave
/// de detalhe. `CrudScreen::DETAIL` do PHP.
pub(crate) fn parse(key: &str) -> Option<(String, i64, usize)> {
    let (parent, rest) = key.rsplit_once("..")?;
    let (id, index) = rest.split_once('.')?;
    let canonical = |s: &str, max: usize| !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'));
    if parent.is_empty() || !canonical(id, 18) || id == "0" || !canonical(index, 4) {
        return None;
    }
    Some((parent.to_owned(), id.parse().ok()?, index.parse().ok()?))
}

/// A chave da tela de detalhe `index` da linha `id` (`CrudScreen::detailKey`).
pub(crate) fn key(parent: &str, id: i64, index: usize) -> String {
    format!("{parent}..{id}.{index}")
}

/// Uma entrada usavel de `masterDetail` (`detailConfig`): o model (ou a tabela), a chave estrangeira
/// e o titulo.
pub(crate) struct Detail {
    pub model: String,
    pub table: Option<String>,
    pub foreign_key: String,
    pub title: Option<String>,
}

pub(crate) fn entries(cfg: &ScreenConfig) -> Vec<Value> {
    match cfg.key("masterDetail") {
        Some(Value::Array(list)) => list.clone(),
        _ => Vec::new(),
    }
}

/// `masterDetail` tem alguma entrada (o `features.masterDetail` do PHP: `! empty(...)`).
pub(crate) fn enabled(cfg: &ScreenConfig) -> bool {
    match cfg.key("masterDetail") {
        Some(Value::Array(list)) => !list.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
        Some(other) => crate::render::php_truthy(other),
        None => false,
    }
}

pub(crate) fn config(cfg: &ScreenConfig, index: usize) -> Option<Detail> {
    let entry = entries(cfg).into_iter().nth(index)?;
    let text = |k: &str| entry.get(k).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_owned();
    let (model, table, foreign_key) = (text("model"), text("table"), text("foreignKey"));
    if (model.is_empty() && table.is_empty()) || foreign_key.is_empty() {
        return None;
    }
    let title = Some(text("title")).filter(|t| !t.is_empty());
    Some(Detail { model, table: Some(table).filter(|t| !t.is_empty()), foreign_key, title })
}

/// A tabela do filho: `table`, senao o model pela convencao (`TicketNote` → `ticket_notes`, depois
/// `ticket_note`), so uma tabela que existe.
async fn table_of(detail: &Detail) -> laravel::Result<Option<String>> {
    let mut catalog = Catalog::with("", Vec::new());
    if let Some(table) = &detail.table {
        return Ok((is_plain(table) && catalog.has_table(table).await?).then(|| table.clone()));
    }
    let base = detail.model.rsplit(['\\', '/']).next().unwrap_or_default();
    if base.is_empty() || !base.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Ok(None);
    }
    let snake = crate::relations::to_snake(base);
    for table in [crate::relations::plural(&snake), snake] {
        if catalog.has_table(&table).await? {
            return Ok(Some(table));
        }
    }
    Ok(None)
}

/// A definicao de uma tela de detalhe (`CrudRuntimeResolver::detail`), ou None (404). O pai passa
/// pela mesma porta (`Runtime::new`): sem ler o pai, nada abaixo dele.
pub(crate) async fn resolve(key: &str, request: &Request) -> laravel::Result<Option<Screen>> {
    let Some((parent_key, id, index)) = parse(key) else { return Ok(None) };
    if key.matches("..").count() > MAX_DETAIL_DEPTH {
        return Ok(None);
    }
    let parent = Runtime::new(&parent_key, request, false).await?;
    build(&parent, key, id, index).await
}

/// O mesmo fora de um pedido (o worker da exportacao em fila de uma tela de detalhe): o pai pelo
/// dono gravado no pedido, a linha no escopo dele.
pub(crate) async fn resolve_owner(key: &str, user: Option<Value>, company: Option<i64>) -> laravel::Result<Option<Screen>> {
    let Some((parent_key, id, index)) = parse(key) else { return Ok(None) };
    if key.matches("..").count() > MAX_DETAIL_DEPTH {
        return Ok(None);
    }
    let Some(parent) = Box::pin(Runtime::for_owner(&parent_key, user, company)).await? else { return Ok(None) };
    build(&parent, key, id, index).await
}

/// O que a tela de detalhe leva da tela registrada da mesma tabela. Sem `unhashed`, uma senha que a
/// tela guarda como veio era gravada com hash pelo detalhe; sem `hidden`, uma coluna que nunca sai do
/// servidor saia pelo detalhe.
fn inherit(screen: &mut Screen, registered: Screen) {
    screen.gate = registered.gate;
    screen.hooks = registered.hooks;
    screen.unhashed = registered.unhashed;
    screen.hidden = registered.hidden;
    screen.label = registered.label;
}

async fn build(parent: &Runtime, key: &str, id: i64, index: usize) -> laravel::Result<Option<Screen>> {
    let Some(detail) = config(&parent.cfg, index) else { return Ok(None) };
    if !parent.reaches(&id.to_string()).await? {
        return Ok(None);
    }
    let Some(table) = table_of(&detail).await? else { return Ok(None) };
    if !is_plain(&detail.foreign_key) || !Catalog::with("", Vec::new()).has_column(&table, &detail.foreign_key).await? {
        return Ok(None);
    }
    let mut screen = Screen::new(key, &table);
    if let Some(registered) = screens::by_table(&table) {
        inherit(&mut screen, registered);
    }
    screen.in_menu = false;
    screen.locked = vec![(detail.foreign_key, id.to_string())];
    // A config da mesma rota do pai, caindo na global do model (`detailScreen` do PHP).
    screen.config_route = Some(parent.screen.route());
    Ok(Some(screen))
}

/// O filtro travado da tela como condicao (`where($col, $val)` de cada trava), qualificado pela
/// tabela. Um valor que nao cabe no tipo da coluna nao acha nada.
pub(crate) fn locked_condition(screen: &Screen, cfg: &ScreenConfig, qualify: bool) -> Option<Condition> {
    let table = &cfg.table;
    let mut out: Option<Condition> = None;
    for (field, value) in &screen.locked {
        if !is_plain(field) {
            continue;
        }
        let name = if qualify { format!("{table}.{field}") } else { field.clone() };
        let kind = cfg.column_type(field).unwrap_or("bigint");
        let condition = match crate::filters::bind(kind, value) {
            Some(v) => col(name).eq(v),
            // Nunca verdadeiro: a trava nao cabe na coluna.
            None => col(if qualify { format!("{table}.id") } else { "id".to_owned() }).is_null() & col(if qualify { format!("{table}.id") } else { "id".to_owned() }).is_not_null(),
        };
        out = Some(match out {
            Some(acc) => acc & condition,
            None => condition,
        });
    }
    out
}

/// As travas como valores a gravar (`applyWriteScope`): coluna e valor no tipo dela.
pub(crate) fn locked_values(screen: &Screen, cfg: &ScreenConfig) -> Vec<(String, laravel::db::Value<'static>)> {
    screen
        .locked
        .iter()
        .filter(|(field, _)| is_plain(field) && cfg.has_column(field))
        .filter_map(|(field, value)| crate::filters::bind(cfg.column_type(field).unwrap_or("bigint"), value).map(|v| (field.clone(), v)))
        .collect()
}

/// `GET {screen}/{id}/details`: as telas de detalhe da linha. Cada uma e a chave de uma tela que a
/// API inteira serve; uma que esta pessoa nao le (ou sem config) vem `available: false`.
pub async fn details(Params((key, id)): Params<(String, String)>, request: Request) -> laravel::Result<impl IntoResponse> {
    let crud = Runtime::new(&key, &request, false).await?;
    if !enabled(&crud.cfg) {
        laravel::abort!(404);
    }
    let Some(row_id) = id.parse::<i64>().ok().filter(|n| *n > 0 && id.bytes().all(|b| b.is_ascii_digit())) else { laravel::abort!(404) };
    if !crud.reaches(&id).await? {
        laravel::abort!(404);
    }
    let mut out = Vec::new();
    for (index, _) in entries(&crud.cfg).iter().enumerate() {
        let Some(detail) = config(&crud.cfg, index) else { continue };
        let child_key = self::key(&key, row_id, index);
        let child = match Box::pin(Runtime::new(&child_key, &request, false)).await {
            Ok(child) => Some(child),
            Err(error) if (400..500).contains(&error.status().as_u16()) => None,
            Err(error) => return Err(error),
        };
        // Nunca o caminho do model como titulo: e um nome de classe.
        let title = detail.title.clone().unwrap_or_else(|| child.as_ref().map(|c| c.cfg.title.clone()).unwrap_or_default());
        out.push(json!({ "index": index, "title": title, "screen": child_key, "available": child.is_some() }));
    }
    Ok(Json(json!({ "data": out })))
}

/// O id de uma linha como o cliente mandou (so digitos), em texto.
pub(crate) fn row_id(value: &Value) -> Option<String> {
    let text = scalar_text(value);
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chave_de_detalhe_canonica() {
        // CrudScreen::parseDetailKey / detailKey
        assert_eq!(parse("tickets..12.0"), Some(("tickets".into(), 12, 0)));
        assert_eq!(parse("tickets..12.0..3.1"), Some(("tickets..12.0".into(), 3, 1)), "um detalhe de um detalhe");
        assert_eq!(key("tickets", 12, 0), "tickets..12.0");
        for bad in ["tickets", "tickets..012.0", "tickets..0.0", "tickets..12.01", "..12.0", "tickets..12", "tickets..a.0", "tickets..12.12345", "tickets..1234567890123456789.0"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn detalhe_herda_as_senhas_sem_hash_e_as_ocultas_da_tela_registrada() {
        let mut registered = Screen::new("devices", "devices");
        registered.unhashed = vec!["pin".into()];
        registered.hidden = vec!["secret".into()];
        registered.label = Some("Aparelhos".into());
        let mut detail = Screen::new("tickets..3.0", "devices");
        inherit(&mut detail, registered);
        assert_eq!(detail.unhashed, ["pin"]);
        assert_eq!(detail.hidden, ["secret"]);
        assert_eq!(detail.label.as_deref(), Some("Aparelhos"));
        assert_eq!(detail.key, "tickets..3.0");
    }

    #[test]
    fn entrada_usavel_do_master_detail() {
        let screen = Screen::new("tickets", "tickets");
        let columns = vec![("id".to_owned(), "bigint".to_owned(), "NO".to_owned())];
        let cfg = crate::config::build(&screen, &columns, json!({
            "masterDetail": [
                {"model": "App\\Models\\TicketNote", "foreignKey": "ticket_id", "title": " Notas "},
                {"model": "", "foreignKey": "x"},
                {"table": "ticket_logs", "foreignKey": "ticket_id"},
            ]
        }));
        assert!(enabled(&cfg));
        let first = config(&cfg, 0).unwrap();
        assert_eq!((first.model.as_str(), first.foreign_key.as_str(), first.title.as_deref()), ("App\\Models\\TicketNote", "ticket_id", Some("Notas")));
        assert!(config(&cfg, 1).is_none(), "sem model nao e usavel");
        assert_eq!(config(&cfg, 2).unwrap().table.as_deref(), Some("ticket_logs"));
        assert!(config(&cfg, 9).is_none());
        let off = crate::config::build(&screen, &columns, json!({ "masterDetail": [] }));
        assert!(!enabled(&off));
    }

    #[test]
    fn trava_na_consulta_e_na_gravacao() {
        let mut screen = Screen::new("tickets..3.0", "ticket_notes");
        screen.locked = vec![("ticket_id".into(), "3".into())];
        let columns = vec![("id".to_owned(), "bigint".to_owned(), "NO".to_owned()), ("ticket_id".to_owned(), "bigint".to_owned(), "NO".to_owned())];
        let cfg = crate::config::build(&screen, &columns, Value::Null);
        assert!(locked_condition(&screen, &cfg, true).is_some());
        let values = locked_values(&screen, &cfg);
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].0, "ticket_id");
        assert!(locked_condition(&Screen::new("t", "t"), &cfg, true).is_none(), "sem trava, sem condicao");
    }
}
