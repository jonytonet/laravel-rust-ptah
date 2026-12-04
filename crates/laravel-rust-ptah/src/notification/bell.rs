//! O sino da barra do topo para o @ptah-ui/kit (`core/admin/shell.ts`): o `ShellExtrasApiController`
//! + `NotificationBell` do PHP. Com o modulo desligado, `GET` responde `enabled: false` e as
//! acoes 404. O dono vai sempre no WHERE; o id de outra pessoa e um 404 no `open` (nada marcado)
//! e um nada no `dismiss`.

use laravel::prelude::*;
use serde_json::{Map, Value, json};

use super::{current, dismiss, list, listener, mark_all_read, mark_read, safe_url, unread_count};
use crate::lang::{choice, t};

/// A empresa do sino (`NotificationBell::companyId`): a da sessao, com `multi_company`.
fn company(request: &Request) -> Option<i64> {
    if !crate::modules::current().multi_company {
        return None;
    }
    crate::company::session_company(request)
}

/// O que o dropdown desenha de uma notificacao — nunca a linha (user_id, company_id, dedupe_key
/// ficam no servidor). A URL e a segura: um esquema perigoso volta null.
fn row_json(row: &Map<String, Value>) -> Value {
    let created = row.get("created_at").and_then(Value::as_str).and_then(crate::php::parse_datetime);
    let age = row.get("age").and_then(Value::as_i64).unwrap_or(0).max(0) as u64;
    let text = |key: &str| row.get(key).filter(|v| !v.is_null()).map(crate::render::php_string);
    json!({
        "id": row.get("id").and_then(Value::as_i64).unwrap_or(0),
        "type": text("type"),
        "title": text("title").unwrap_or_default(),
        "body": text("body"),
        "icon": text("icon"),
        "url": safe_url(text("url").as_deref()),
        "action_label": text("action_label").filter(|l| !l.is_empty()),
        "read": row.get("read_at").is_some_and(|v| !v.is_null()),
        "created_at": created.map(|dt| format!("{}+00:00", dt.strftime("%Y-%m-%dT%H:%M:%S"))),
        "created_at_human": created.map(|_| crate::lang::ago(crate::lang::current(), age)),
    })
}

/// `bellPayload`: o badge, o intervalo, o canal (com o broadcast) e, com o dropdown aberto, a lista.
async fn payload(request: &Request, with_items: bool) -> laravel::Result<Map<String, Value>> {
    let settings = current();
    let user = crate::permission::service::user_of(request).await?;
    let company = company(request);
    let unread = match user {
        Some(user) => unread_count(user, company).await?,
        None => 0,
    };
    let items = if with_items {
        let rows = match user {
            Some(user) => list(user, company, settings.dropdown_limit).await?,
            None => Vec::new(),
        };
        Value::Array(rows.iter().map(row_json).collect())
    } else {
        Value::Null
    };
    let mut out = Map::new();
    out.insert("enabled".into(), json!(true));
    out.insert("unread".into(), json!(unread));
    out.insert("poll_ms".into(), json!(settings.poll_ms()));
    out.insert("broadcast".into(), listener(user));
    out.insert("items".into(), items);
    // A pagina "ver todas" ainda nao existe (nem no PHP).
    out.insert("view_all_url".into(), Value::Null);
    Ok(out)
}

fn with(mut head: Map<String, Value>, tail: Map<String, Value>) -> Json<Value> {
    head.extend(tail);
    Json(Value::Object(head))
}

/// O id da rota (`whereNumber('id')`): outro texto e um 404.
fn numeric(id: &str) -> laravel::Result<i64> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        laravel::abort!(404);
    }
    id.parse::<i64>().map_err(|_| laravel::abort(404))
}

/// `GET /ptah/api/notifications[?items=1]`: com o dropdown fechado, a lista nem e consultada.
pub async fn index(request: Request) -> laravel::Result<Json<Value>> {
    if !current().enabled {
        // O sino nem existe com o modulo desligado: o cliente nao desenha nada.
        return Ok(Json(json!({ "enabled": false, "unread": 0, "poll_ms": null, "items": null, "view_all_url": null })));
    }
    let with_items = crate::admin::boolean(&crate::admin::query(&request), "items", false);
    Ok(Json(Value::Object(payload(&request, with_items).await?)))
}

/// `POST /ptah/api/notifications/{id}/open`: marca lida e diz para onde ir. O id tem de estar na
/// lista do proprio usuario (a mesma busca do `openItem`): de outra pessoa, 404 e nada marcado.
pub async fn open(Params(id): Params<String>, request: Request) -> laravel::Result<Json<Value>> {
    if !current().enabled {
        laravel::abort!(404);
    }
    let id = numeric(&id)?;
    let settings = current();
    let Some(user) = crate::permission::service::user_of(&request).await? else { laravel::abort!(404) };
    let rows = list(user, company(&request), settings.dropdown_limit).await?;
    let Some(row) = rows.iter().find(|r| r.get("id").and_then(Value::as_i64) == Some(id)) else { laravel::abort!(404) };
    mark_read(id, user).await?;
    let redirect = safe_url(row.get("url").and_then(Value::as_str));
    let mut head = Map::new();
    head.insert("ok".into(), json!(true));
    head.insert("redirect".into(), json!(redirect));
    Ok(with(head, payload(&request, true).await?))
}

/// `POST /ptah/api/notifications/read-all`: as nao lidas da empresa ativa viram lidas, com o toast.
pub async fn read_all(request: Request) -> laravel::Result<Json<Value>> {
    if !current().enabled {
        laravel::abort!(404);
    }
    let count = match crate::permission::service::user_of(&request).await? {
        Some(user) => mark_all_read(user, company(&request)).await?,
        None => 0,
    };
    // O badge some e a lista quase nao muda (as lidas continuam nela): sem um aviso, parecia
    // que o clique nao fez nada.
    let message = if count > 0 {
        json!({ "text": choice("notif_marked_read", count), "level": "success" })
    } else {
        json!({ "text": t("notif_none_unread"), "level": "primary" })
    };
    let mut head = Map::new();
    head.insert("ok".into(), json!(true));
    head.insert("messages".into(), json!([message]));
    Ok(with(head, payload(&request, true).await?))
}

/// `POST /ptah/api/notifications/{id}/dismiss`: o UPDATE ja leva o dono; o id de outra pessoa
/// nao muda nada (e a resposta e a mesma).
pub async fn dismiss_one(Params(id): Params<String>, request: Request) -> laravel::Result<Json<Value>> {
    if !current().enabled {
        laravel::abort!(404);
    }
    let id = numeric(&id)?;
    if let Some(user) = crate::permission::service::user_of(&request).await? {
        dismiss(id, user).await?;
    }
    let mut head = Map::new();
    head.insert("ok".into(), json!(true));
    Ok(with(head, payload(&request, true).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linha_do_dropdown_sem_o_que_e_do_servidor() {
        // the_open_dropdown_lists_only_the_users_own_notifications_whitelisted
        let row = json!({
            "id": 3, "user_id": 9, "company_id": 1, "dedupe_key": "k", "type": "info", "category": "c",
            "title": "Com link", "body": "Corpo", "icon": null, "url": "/orders/1", "action_label": "Abrir",
            "read_at": null, "created_at": "2026-12-02T10:00:00", "age": 300
        });
        let out = row_json(row.as_object().unwrap());
        let keys: Vec<&String> = out.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["id", "type", "title", "body", "icon", "url", "action_label", "read", "created_at", "created_at_human"]);
        assert_eq!(out["url"], json!("/orders/1"));
        assert_eq!(out["read"], json!(false));
        assert_eq!(out["created_at"], json!("2026-12-02T10:00:00+00:00"));
        assert_eq!(out["created_at_human"], json!("há 5 minutos"));
        let bad = json!({ "id": 4, "title": "Link perigoso", "url": "javascript:alert(1)", "action_label": "", "read_at": "2026-12-02T10:00:00", "created_at": null });
        let out = row_json(bad.as_object().unwrap());
        assert_eq!(out["url"], Value::Null, "o esquema perigoso nunca vira href nem redirect");
        assert_eq!(out["action_label"], Value::Null);
        assert_eq!(out["read"], json!(true));
    }
}
