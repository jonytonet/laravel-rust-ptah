//! As notificacoes configuradas por tela (`CrudNotificationDispatcher` + `SendCrudNotificationJob`
//! do PHP): `notifications.rules` na config salva (`crud_configs.config`), cada regra com
//! `event` (created/updated/deleted), `audience` (user/role/staff) + `audienceValue`, `title`,
//! `body`, `url` (com `%coluna%`), `type`, `category`, `icon`, `actionLabel`, `notifySelf`.
//!
//! O motor das telas chama `Rules::load` + `fire` depois de gravar (criar, editar, excluir,
//! restaurar, excluir em massa): cada regra do evento vira um job na fila (`ptah.notification`)
//! com o texto ja resolvido — uma exclusao ainda tem o `#42` quando o job roda. Fora de uma
//! transacao a gravacao ja foi confirmada; dentro de uma `db::transaction` do app, o Laravel
//! Rust so empurra o job depois do commit (e descarta no rollback), como o `afterCommit` do PHP.
//!
//! No Rust nao ha model nem trait (`SendsCrudNotifications`): as regras na config e o modulo
//! ligado bastam. Uma falha aqui nunca derruba a gravacao (fica no log).

use laravel::prelude::*;
use laravel::queue::{Queueable, job};
use serde_json::{Map, Value};

use super::{Notification, current, fit, to_all, to_role, to_user};
use crate::row::JsonRow;

/// As regras da tela e a lista dos placeholders permitidos.
#[derive(Debug, Clone)]
pub(crate) struct Rules {
    rules: Vec<Map<String, Value>>,
    allow: Vec<String>,
}

impl Rules {
    /// As regras da tabela (None: o modulo desligado — sem consulta nenhuma — ou nenhuma regra).
    /// Vence a primeira linha de `crud_configs` do model, pela `route` (a global, `''`, primeiro),
    /// com `notifications.rules` nao vazio; as de outras linhas nao se somam.
    pub(crate) async fn load(table: &str) -> Option<Self> {
        if !current().enabled {
            return None;
        }
        match Self::query(table).await {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(table, %error, "[Ptah] CRUD notification rules could not be read");
                None
            }
        }
    }

    async fn query(table: &str) -> laravel::Result<Option<Self>> {
        let rows = laravel::db::query!("SELECT config FROM crud_configs WHERE model = {table} ORDER BY route").select_as::<JsonRow>().await?;
        for JsonRow(row) in rows {
            let config = match row.get("config") {
                Some(Value::String(text)) => serde_json::from_str::<Value>(text).unwrap_or(Value::Null),
                Some(other) => other.clone(),
                None => Value::Null,
            };
            if let Some(found) = Self::from_config(&config) {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// As regras de uma config (as entradas nao sao garantidamente objetos: o JSON pode ter sido
    /// editado a mao) e os placeholders: as colunas da config sem `colsPermission`, mais a chave
    /// primaria — a nao ser que a config feche justamente ela (a restricao vence).
    pub(crate) fn from_config(config: &Value) -> Option<Self> {
        let rules: Vec<Map<String, Value>> = config.get("notifications")?.get("rules")?.as_array()?.iter().filter_map(|r| r.as_object().cloned()).collect();
        if config["notifications"]["rules"].as_array().is_none_or(Vec::is_empty) {
            return None;
        }
        let cols = config.get("cols").and_then(Value::as_array).cloned().unwrap_or_default();
        let restricted = |c: &Value| c.get("colsPermission").is_some_and(crate::render::php_truthy);
        let mut allow: Vec<String> = Vec::new();
        for c in &cols {
            let name = c.get("colsNomeFisico").map(crate::render::php_string).unwrap_or_default();
            if name.is_empty() || restricted(c) || !c.is_object() {
                continue;
            }
            allow.push(name);
        }
        let primary = "id";
        let pk_restricted = cols.iter().any(|c| c.get("colsNomeFisico").and_then(Value::as_str) == Some(primary) && restricted(c));
        if !allow.iter().any(|a| a == primary) && !pk_restricted {
            allow.push(primary.to_owned());
        }
        Some(Self { rules, allow })
    }

    /// Ha regra para este evento (a exclusao em massa so le as linhas antes se houver).
    pub(crate) fn wants(&self, event: &str) -> bool {
        self.rules.iter().any(|r| r.get("event").and_then(Value::as_str) == Some(event))
    }

    /// As regras do evento para esta linha: o texto resolvido e o job na fila. `request`: quem
    /// disparou (excluido da audiencia sem `notifySelf`) e a empresa da sessao.
    pub(crate) async fn fire(&self, event: &str, row: &Map<String, Value>, request: &Request) {
        if !self.wants(event) {
            return;
        }
        let actor = crate::permission::service::user_of(request).await.ok().flatten();
        let company = company_of(row, request);
        for rule in self.rules.iter().filter(|r| r.get("event").and_then(Value::as_str) == Some(event)) {
            let Some(job) = self.job(rule, row, actor, company) else { continue };
            let connection = current().queue_connection.filter(|c| !c.trim().is_empty());
            let dispatched = match connection {
                // Sem worker: `sync` entrega so as notificacoes no proprio pedido.
                Some(connection) => job.dispatch().on_connection(connection).await.map(|_| ()),
                None => job.dispatch().await.map(|_| ()),
            };
            if let Err(error) = dispatched {
                tracing::warn!(event, %error, "[Ptah] CRUD notification could not be queued");
            }
        }
    }

    /// O job de uma regra (None: o titulo resolvido vazio — nada vai para a fila).
    pub(crate) fn job(&self, rule: &Map<String, Value>, row: &Map<String, Value>, actor: Option<i64>, company: Option<i64>) -> Option<SendCrudNotification> {
        let text = |key: &str| rule.get(key).map(crate::render::php_string).unwrap_or_default();
        let title = resolve(&text("title"), row, &self.allow);
        if title.is_empty() {
            return None;
        }
        let body = resolve(&text("body"), row, &self.allow);
        let url = resolve(&text("url"), row, &self.allow);
        let optional = |value: String| if value.is_empty() { Value::Null } else { Value::String(value) };
        let kind = rule.get("type").filter(|v| !v.is_null()).map_or_else(|| "info".to_owned(), crate::render::php_string);
        let mut payload = Map::new();
        payload.insert("type".into(), Value::String(kind));
        payload.insert("category".into(), optional(text("category")));
        payload.insert("title".into(), Value::String(title));
        payload.insert("body".into(), optional(body));
        payload.insert("icon".into(), optional(text("icon")));
        payload.insert("url".into(), optional(url));
        payload.insert("action_label".into(), optional(text("actionLabel")));
        payload.insert("company_id".into(), company.map_or(Value::Null, Value::from));
        let payload = fit(&Notification(payload)).0;
        let notify_self = rule.get("notifySelf").is_some_and(crate::render::php_truthy);
        Some(SendCrudNotification {
            audience: rule.get("audience").map_or_else(|| "user".to_owned(), crate::render::php_string),
            audience_value: text("audienceValue"),
            payload: Value::Object(payload),
            company_id: company,
            except_user_id: if notify_self { None } else { actor },
        })
    }
}

/// A empresa da notificacao: a da propria linha quando a tabela tem `company_id` (mesmo nula);
/// so sem a coluna, a da sessao (com `multi_company`).
fn company_of(row: &Map<String, Value>, request: &Request) -> Option<i64> {
    if let Some(value) = row.get("company_id") {
        return super::int_of(value);
    }
    if !crate::modules::current().multi_company {
        return None;
    }
    crate::company::session_company(request)
}

/// `%coluna%` pelo valor da linha — so as colunas permitidas; o resto vira vazio, nunca o valor cru.
pub(crate) fn resolve(template: &str, row: &Map<String, Value>, allow: &[String]) -> String {
    if template.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('%') {
        let after = &rest[start + 1..];
        let name_len = after.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'_').count();
        if name_len > 0 && after.as_bytes().get(name_len) == Some(&b'%') {
            out.push_str(&rest[..start]);
            let name = &after[..name_len];
            if allow.iter().any(|a| a == name) {
                out.push_str(&display(row.get(name)));
            }
            rest = &after[name_len + 1..];
        } else {
            out.push_str(&rest[..=start]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// O valor como o `(string) $model->getAttribute()` o escreve: um instante `Y-m-d H:i:s`.
fn display(value: Option<&Value>) -> String {
    let Some(value) = value.filter(|v| !v.is_null()) else { return String::new() };
    let text = crate::render::php_string(value);
    let b = text.as_bytes();
    if b.len() >= 19 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' && b[16] == b':' && !text.ends_with('Z') && !text[19..].contains('+') {
        return format!("{} {}", &text[..10], &text[11..19]);
    }
    text
}

/// Uma linha mudou numa edicao (o evento `updated` do Eloquent so sai com algo sujo): alguma
/// coluna de antes, alem do `updated_at`, tem outro valor depois.
pub(crate) fn changed(before: &Map<String, Value>, after: &Map<String, Value>) -> bool {
    before.iter().any(|(key, value)| key != "updated_at" && after.get(key).is_some_and(|now| now != value))
}

// ── O job ───────────────────────────────────────────────────────────────────

/// Entrega UMA regra a sua audiencia (`SendCrudNotificationJob`): so escalares e o payload ja
/// resolvido, nunca a linha.
#[derive(Debug, Clone, Queueable)]
pub struct SendCrudNotification {
    pub audience: String,
    pub audience_value: String,
    pub payload: Value,
    pub company_id: Option<i64>,
    pub except_user_id: Option<i64>,
}

#[job(name = "ptah.notification", tries = 2, backoff = 30.seconds())]
impl SendCrudNotification {
    async fn handle(self) -> laravel::Result<()> {
        // Uma notificacao nunca derruba a gravacao que a disparou (com `sync` o job roda no pedido).
        if let Err(error) = self.deliver().await {
            tracing::warn!(audience = %self.audience, %error, "[Ptah] CRUD notification delivery failed");
        }
        Ok(())
    }
}

impl SendCrudNotification {
    async fn deliver(&self) -> laravel::Result<u64> {
        let data = Notification::from_json(&self.payload);
        match self.audience.as_str() {
            "user" => {
                let Ok(user) = self.audience_value.trim().parse::<i64>() else { return Ok(0) };
                if user <= 0 || self.except_user_id == Some(user) {
                    return Ok(0);
                }
                to_user(user, &data).await
            }
            "role" => to_role(&self.audience_value, &data, self.company_id, self.except_user_id).await,
            "staff" => to_all(&data, self.company_id, true, self.except_user_id).await,
            _ => Ok(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config(rules: Value) -> Value {
        json!({
            "cols": [
                { "colsNomeFisico": "name" },
                { "colsNomeFisico": "secret", "colsPermission": "stub.secret" },
                { "colsNomeFisico": "company_id" },
            ],
            "notifications": { "rules": rules },
        })
    }

    fn row() -> Map<String, Value> {
        json!({ "id": 42, "name": "Rex", "secret": "s3cr3t", "company_id": 7, "created_at": "2026-12-02T10:30:00" }).as_object().unwrap().clone()
    }

    #[test]
    fn sem_regras_nada() {
        // config_without_the_notifications_key_dispatches_nothing / an_empty_rules_array_dispatches_nothing
        assert!(Rules::from_config(&json!({ "cols": [] })).is_none());
        assert!(Rules::from_config(&config(json!([]))).is_none());
        assert!(Rules::from_config(&json!({ "notifications": { "rules": "x" } })).is_none());
        // Fora de uma requisicao o modulo esta desligado: nenhuma consulta.
        assert!(!current().enabled);
    }

    #[test]
    fn payload_resolvido_por_evento() {
        // created/updated/deleted_dispatches_one_job_with_the_resolved_payload
        let rules = Rules::from_config(&config(json!([
            { "event": "created", "audience": "user", "audienceValue": "5", "title": "Novo: %name%", "body": "#%id%", "url": "/stubs/%id%", "type": "success", "category": "", "icon": "bx bx-bell", "actionLabel": "Abrir" },
            "lixo editado a mao",
            { "event": "deleted", "audience": "role", "audienceValue": "Financeiro", "title": "Removido %name%" },
        ])))
        .unwrap();
        assert!(rules.wants("created") && rules.wants("deleted") && !rules.wants("updated"));
        let job = rules.job(&rules.rules[0], &row(), Some(9), Some(7)).unwrap();
        assert_eq!(job.audience, "user");
        assert_eq!(job.audience_value, "5");
        assert_eq!(job.except_user_id, Some(9), "o autor fica de fora por padrao");
        assert_eq!(
            job.payload,
            json!({ "type": "success", "category": null, "title": "Novo: Rex", "body": "#42", "icon": "bx bx-bell", "url": "/stubs/42", "action_label": "Abrir", "company_id": 7 })
        );
        let deleted = rules.job(&rules.rules[1], &row(), None, Some(7)).unwrap();
        assert_eq!((deleted.audience.as_str(), deleted.payload["type"].as_str(), deleted.except_user_id), ("role", Some("info"), None));
    }

    #[test]
    fn placeholders_so_das_colunas_permitidas() {
        // a_column_restricted_by_colspermission_resolves_to_an_empty_string_even_for_a_master_actor
        // an_unknown_placeholder_resolves_to_an_empty_string
        let rules = Rules::from_config(&config(json!([{ "event": "created", "title": "x" }]))).unwrap();
        assert_eq!(resolve("%name% [%secret%] %nope% %id%", &row(), &rules.allow), "Rex []  42");
        assert_eq!(resolve("100% feito %name", &row(), &rules.allow), "100% feito %name");
        assert_eq!(resolve("%created_at%", &row(), &["created_at".to_owned()]), "2026-12-02 10:30:00");
        // an_unrestricted_primary_key_still_resolves_even_without_a_column_entry
        assert!(rules.allow.contains(&"id".to_owned()));
        // a_restricted_primary_key_is_not_smuggled_in_through_the_pk_allowance
        let closed = Rules::from_config(&json!({ "cols": [{ "colsNomeFisico": "id", "colsPermission": "x.id" }], "notifications": { "rules": [{ "event": "created", "title": "#%id%" }] } })).unwrap();
        assert_eq!(resolve("#%id%", &row(), &closed.allow), "#");
    }

    #[test]
    fn titulo_vazio_nao_vai_para_a_fila_e_o_longo_e_cortado() {
        // a_title_over_180_chars_is_truncated_and_the_insert_succeeds
        let rules = Rules::from_config(&config(json!([
            { "event": "created", "title": "%secret%" },
            { "event": "created", "title": format!("{}%name%", "a".repeat(178)) },
        ])))
        .unwrap();
        assert!(rules.job(&rules.rules[0], &row(), None, None).is_none(), "titulo vazio depois de resolver: nada");
        let long = rules.job(&rules.rules[1], &row(), None, None).unwrap();
        assert_eq!(long.payload["title"].as_str().unwrap().chars().count(), 180);
    }

    #[test]
    fn notify_self_e_sem_autor() {
        // notify_self_true_includes_the_actor / without_an_authenticated_actor_nobody_is_excluded
        let rules = Rules::from_config(&config(json!([{ "event": "updated", "audience": "staff", "title": "x", "notifySelf": true }]))).unwrap();
        assert_eq!(rules.job(&rules.rules[0], &row(), Some(9), None).unwrap().except_user_id, None);
        let rules = Rules::from_config(&config(json!([{ "event": "updated", "audience": "staff", "title": "x" }]))).unwrap();
        assert_eq!(rules.job(&rules.rules[0], &row(), None, None).unwrap().except_user_id, None);
    }

    #[test]
    fn edicao_sem_mudanca_nao_e_updated() {
        let before = row();
        let mut after = row();
        after.insert("updated_at".into(), json!("2026-12-02T11:00:00"));
        assert!(!changed(&before, &after));
        after.insert("name".into(), json!("Rex II"));
        assert!(changed(&before, &after));
    }
}
