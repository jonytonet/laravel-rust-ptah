//! Rascunho do formulario (F4-A): o `HasCrudFormDraft` + `ExtrasApiController::draft` do PHP.
//!
//! ```json
//! "formDraft": { "enabled": true, "exclude": ["cpf"], "ttlDays": 7 }
//! ```
//!
//! O que a pessoa digitou no modal sobrevive a fechar, guardado no NAVEGADOR (localStorage). O
//! servidor nunca guarda rascunho: a cada abertura ele diz a chave (usuario + tela + novo/edicao
//! do registro), os campos que podem entrar, os valores com que o formulario abriu e, na edicao, a
//! impressao digital do registro. Com o rascunho junto (`draft: {values, version}`) ele ja devolve
//! o formulario restaurado — so os campos que podem entrar, e so se o registro nao mudou desde
//! (senao `discarded`).
//!
//! Nunca vao para um rascunho: senha, upload, atributo escondido, coluna negada, os campos do motor
//! e o `formDraft.exclude`. Sem a chave na tela vale `PTAH_CRUD_FORM_DRAFT` (desligado, como o PHP).

use laravel::prelude::*;
use md5::Digest;
use serde_json::{Map, Value, json};

use crate::config::{HIDDEN, ScreenConfig, scalar_text};
use crate::lang::t;
use crate::runtime::Runtime;

/// `formDraftEnabled`: a tela decide; sem a chave, o padrao do host.
pub(crate) fn enabled(cfg: &ScreenConfig) -> bool {
    match cfg.key("formDraft").and_then(|d| d.get("enabled")) {
        Some(v) => matches!(v, Value::Bool(true)) || v.as_i64() == Some(1) || matches!(v.as_str(), Some("1" | "true")),
        None => crate::settings::current().form_draft,
    }
}

/// `formDraftFields`: os campos do formulario que um rascunho pode levar.
pub(crate) fn fields(cfg: &ScreenConfig) -> Vec<String> {
    let excluded: Vec<String> = match cfg.key("formDraft").and_then(|d| d.get("exclude")) {
        Some(Value::Array(list)) => list.iter().map(scalar_text).collect(),
        Some(Value::Null) | None => Vec::new(),
        Some(other) => vec![scalar_text(other)],
    };
    cfg.form()
        .filter(|c| c.editable && !matches!(c.kind.as_str(), "password" | "image" | "upload" | "file"))
        .filter(|c| !excluded.contains(&c.field) && !cfg.denied.contains(&c.field) && !HIDDEN.contains(&c.field.as_str()) && !c.field.contains("password"))
        .map(|c| c.field.clone())
        .collect()
}

fn md5_hex(text: &str) -> String {
    md5::Md5::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// `formDraftUser`: guard + id (o mesmo id em dois guards sao duas pessoas).
pub(crate) fn user_part(user: Option<&Value>) -> String {
    md5_hex(&format!("web|{}", user.map_or_else(|| "guest".to_owned(), scalar_text)))
}

/// `formDraftPrefix`: `ptah:draft:{usuario}:{tela}:` — a tela e o hash do model e da rota da config
/// (no Rust, a tabela e a chave da tela): duas telas de uma tabela nao dividem rascunho.
pub(crate) fn prefix(cfg: &ScreenConfig, screen: &str, user: Option<&Value>) -> String {
    let hash = md5_hex(&format!("{}|{screen}", cfg.table));
    format!("ptah:draft:{}:{}:", user_part(user), &hash[..12])
}

/// `draftValue`: so escalares (ou nulo) vao para o rascunho.
fn draft_value(value: Option<&Value>) -> Value {
    match value {
        Some(v @ (Value::String(_) | Value::Number(_) | Value::Bool(_))) => v.clone(),
        _ => Value::Null,
    }
}

/// O `json_encode` do PHP (barras e nao-ASCII escapados): a impressao digital do registro.
pub(crate) fn php_json(value: &Value) -> String {
    match value {
        Value::String(s) => {
            let mut out = String::from("\"");
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '/' => out.push_str("\\/"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '\u{8}' => out.push_str("\\b"),
                    '\u{c}' => out.push_str("\\f"),
                    c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                        let mut buf = [0u16; 2];
                        for unit in c.encode_utf16(&mut buf) {
                            out.push_str(&format!("\\u{unit:04x}"));
                        }
                    }
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        Value::Object(map) => format!("{{{}}}", map.iter().map(|(k, v)| format!("{}:{}", php_json(&Value::String(k.clone())), php_json(v))).collect::<Vec<_>>().join(",")),
        Value::Array(list) => format!("[{}]", list.iter().map(php_json).collect::<Vec<_>>().join(",")),
        other => other.to_string(),
    }
}

fn invalid(field: &str, key: &str) -> Response {
    let message = crate::lang::tr(key, &[("label", field), ("attribute", field), ("param", "")]);
    (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "message": message, "errors": { field: [message] } }))).into_response()
}

/// `POST {screen}/form/draft {id?, draft?}`: o contexto do rascunho desta abertura (e, com o
/// rascunho, ele ja restaurado).
pub async fn draft(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.json().unwrap_or(Value::Null);
    let id = match body.get("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(v @ (Value::String(_) | Value::Number(_))) if crate::details::row_id(v).is_some() => crate::details::row_id(v),
        Some(_) => return Ok(invalid("id", "v_integer")),
    };
    let crud = Runtime::new(&key, &request, false).await?;
    if !(if id.is_none() { crud.perms.create } else { crud.perms.update }) {
        return Err(laravel::abort_with(403, t("crud_permission_denied")));
    }
    if !enabled(&crud.cfg) {
        laravel::abort!(404);
    }
    let incoming = match body.get("draft") {
        None | Some(Value::Null) => None,
        Some(Value::Object(d)) if d.get("values").is_some_and(Value::is_object) => Some(d.clone()),
        Some(_) => return Ok(invalid("draft", "v_array")),
    };

    // O formulario como abre: o registro (pelo escopo da tela) ou o em branco.
    let (mut data, row) = match &id {
        Some(id) => {
            let Some(row) = crud.scoped_find(id, false).await? else { laravel::abort!(404) };
            (crate::form::form_data(&crud.cfg, &row), Some(row))
        }
        None => (crud.cfg.form().map(|c| (c.field.clone(), crate::form::blank_value(&crud.cfg, c))).collect::<Map<String, Value>>(), None),
    };
    let fields = fields(&crud.cfg);
    let original: Map<String, Value> = fields.iter().map(|f| (f.clone(), draft_value(data.get(f)))).collect();
    let version = if id.is_some() { md5_hex(&php_json(&Value::Object(original.clone()))) } else { String::new() };

    // O rascunho que veio junto com a abertura: so o do mesmo alvo e, na edicao, da mesma versao.
    let (mut restored, mut discarded) = (false, false);
    if let Some(draft) = incoming {
        let values = draft.get("values").and_then(Value::as_object).cloned().unwrap_or_default();
        let sent_version = match draft.get("version") {
            Some(v @ (Value::String(_) | Value::Number(_) | Value::Bool(_))) => scalar_text(v),
            _ => String::new(),
        };
        if sent_version != version {
            discarded = true;
        } else {
            for field in &fields {
                let Some(value) = values.get(field) else { continue };
                if matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Null) && draft_value(data.get(field)) != *value {
                    data.insert(field.clone(), value.clone());
                    restored = true;
                }
            }
        }
    }
    let target = match &id {
        Some(id) => format!("edit:{id}"),
        None => "new".to_owned(),
    };
    let prefix = prefix(&crud.cfg, &crud.screen.route(), crud.user.as_ref());
    let (restored_data, labels) = if restored {
        let opened = crate::form::payload(&crud.cfg, data.clone(), row.as_ref(), id.is_some()).await?;
        let pick = |source: &Value| -> Map<String, Value> { source.as_object().map(|m| m.iter().filter(|(k, _)| fields.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default() };
        (pick(&opened["data"]), pick(&opened["labels"]))
    } else {
        (Map::new(), Map::new())
    };
    let ttl = crud.cfg.key("formDraft").and_then(|d| d.get("ttlDays")).map_or(7, |v| crate::php::float_of(v) as i64).max(1);
    Ok(Json(json!({
        "key": format!("{prefix}{target}"),
        "prefix": prefix,
        "user": user_part(crud.user.as_ref()),
        "fields": fields,
        "original": original,
        "version": version,
        "ttlDays": ttl,
        "restored": restored,
        "discarded": discarded,
        "data": restored_data,
        "labels": labels,
    }))
    .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(stored: Value) -> ScreenConfig {
        let screen = crate::screens::Screen::new("tickets", "tickets");
        let columns: Vec<(String, String, String)> = [("id", "bigint"), ("title", "character varying"), ("cpf", "character varying"), ("password", "character varying"), ("photo", "text"), ("old_password_hint", "text"), ("created_at", "timestamp")]
            .iter()
            .map(|(c, t)| ((*c).to_owned(), (*t).to_owned(), "YES".to_owned()))
            .collect();
        crate::config::build(&screen, &columns, stored)
    }

    #[test]
    fn campos_que_nunca_entram() {
        // FormDraftTest: draft_never_carries_passwords_uploads_hidden_or_excluded_fields
        let c = cfg(json!({
            "cols": [
                {"colsNomeFisico": "title"}, {"colsNomeFisico": "cpf"}, {"colsNomeFisico": "password", "colsTipo": "password"},
                {"colsNomeFisico": "photo", "colsTipo": "image"}, {"colsNomeFisico": "old_password_hint"}, {"colsNomeFisico": "created_at"},
            ],
            "formDraft": {"enabled": true, "exclude": ["cpf"]},
        }));
        assert_eq!(fields(&c), ["title"]);
        let mut denied = c.clone();
        denied.denied = vec!["title".into()];
        assert!(fields(&denied).is_empty());
    }

    #[test]
    fn ligado_pela_tela_ou_pelo_padrao() {
        assert!(enabled(&cfg(json!({"formDraft": {"enabled": true}}))));
        assert!(enabled(&cfg(json!({"formDraft": {"enabled": "1"}}))));
        assert!(!enabled(&cfg(json!({"formDraft": {"enabled": "yes"}}))), "so true/1/'1'/'true'");
        assert!(!enabled(&cfg(json!({"formDraft": {"enabled": false}}))));
        assert!(!enabled(&cfg(json!({}))), "PTAH_CRUD_FORM_DRAFT desligado por padrao");
        assert!(include_str!("settings.rs").contains("#[env(\"PTAH_CRUD_FORM_DRAFT\", default = false)]"));
    }

    #[test]
    fn chave_e_impressao_digital() {
        let c = cfg(json!({}));
        let p = prefix(&c, "tickets", Some(&json!(7)));
        assert!(p.starts_with(&format!("ptah:draft:{}:", md5_hex("web|7"))));
        assert_eq!(p.len(), "ptah:draft:".len() + 32 + 1 + 12 + 1);
        assert_ne!(p, prefix(&c, "tickets-2", Some(&json!(7))), "duas telas da mesma tabela");
        assert_ne!(user_part(Some(&json!(7))), user_part(Some(&json!(8))));
        assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
        // O json_encode do PHP: barra e acento escapados.
        assert_eq!(php_json(&json!({"a": "b/c", "n": "ção", "x": null, "i": 3, "f": true})), concat!(r#"{"a":"b\/c","n":""#, r"\u00e7\u00e3o", r#"","x":null,"i":3,"f":true}"#));
    }
}
