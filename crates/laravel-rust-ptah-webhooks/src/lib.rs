//! Webhooks for [laravel-rust-ptah](https://crates.io/crates/laravel-rust-ptah): sends the records
//! that ptah writes to other systems.
//!
//! ```ignore
//! PtahServiceProvider::new().plugin(ptah_webhooks::Webhooks::new())
//! ```
//!
//! It adds two screens, for a MASTER: Webhooks, with the addresses that receive the events, and
//! Deliveries, with what was sent to each one.
//!
//! A delivery is stored in the transaction of the record, and a job of the queue sends it. The
//! command `ptah:webhooks-send`, which the schedule runs every minute, sends what is still waiting
//! and tries again what failed.
//!
//! Each delivery is a `POST` with a JSON body and these headers:
//!
//! ```text
//! X-Ptah-Event: updated
//! X-Ptah-Delivery: 42
//! X-Ptah-Timestamp: 1798560000
//! X-Ptah-Signature: sha256=...
//! ```
//!
//! The signature is the HMAC-SHA256, with the secret of the webhook, of the timestamp, a dot, and
//! the body. [`verify`] checks it.

mod deliver;
mod network;

use std::sync::OnceLock;

use laravel::config::app::Environment;
use laravel::crypt;
use laravel::db::{self, Values, col};
use laravel::http::client::reqwest::Url;
use laravel::prelude::*;
use laravel::time::Timestamp;
use ptah::{
    Action, BulkActionHandler, BulkFuture, CrudHooks, Gate, GateFuture, HookContext, HookError, HookFuture, JsonRow, Plugin, PluginFuture, PluginRegistry, Record,
    RecordEvent, RecordListener, Screen,
};
use serde_json::{Map, Value, json};

pub use deliver::{sign, verify};

pub(crate) const HOOKS: &str = "ptah_webhooks";
pub(crate) const DELIVERIES: &str = "ptah_webhook_deliveries";
const SECRET_LENGTH: usize = 16;

laravel::db::migrations!(fn webhook_migrations = "database/migrations");

/// The plugin.
#[derive(Debug, Clone)]
pub struct Webhooks {
    hosts: Vec<String>,
    keep_days: i64,
    portuguese: bool,
}

impl Default for Webhooks {
    fn default() -> Self {
        Self { hosts: Vec::new(), keep_days: 30, portuguese: false }
    }
}

impl Webhooks {
    pub fn new() -> Self {
        Self::default()
    }

    /// Accepts these hosts of the internal network, such as `erp.internal`, and http for them. The
    /// others need https and an address of the internet, except in the local and testing
    /// environments.
    #[must_use]
    pub fn allow(mut self, hosts: &[&str]) -> Self {
        self.hosts.extend(hosts.iter().map(|host| host.trim().to_lowercase()));
        self
    }

    /// For how many days the finished deliveries stay. The default is 30.
    #[must_use]
    pub fn keep(mut self, days: u32) -> Self {
        self.keep_days = i64::from(days.max(1));
        self
    }

    /// The language of the application.
    pub(crate) fn say<'a>(&self, english: &'a str, portuguese: &'a str) -> &'a str {
        if self.portuguese { portuguese } else { english }
    }

    /// A host that may be in the internal network, and use http.
    pub(crate) fn open(&self, host: &str) -> bool {
        matches!(laravel::config().app.env, Environment::Local | Environment::Testing) || self.hosts.iter().any(|h| h.eq_ignore_ascii_case(host))
    }

    /// Why an address cannot receive deliveries, or None.
    pub(crate) fn refusal(&self, address: &str) -> Option<&'static str> {
        let Some(url) = Url::parse(address).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some_and(|h| !h.is_empty())) else {
            return Some(self.say("The address is invalid.", "O endereço é inválido."));
        };
        if !url.username().is_empty() || url.password().is_some() {
            return Some(self.say("The address cannot have a user and a password.", "O endereço não pode ter usuário e senha."));
        }
        if url.scheme() != "https" && !self.open(url.host_str().unwrap_or_default()) {
            return Some(self.say("The address must start with https://.", "O endereço deve começar com https://."));
        }
        None
    }

    fn short_secret(&self) -> String {
        let (en, pt) = (format!("Type a secret with at least {SECRET_LENGTH} characters."), format!("Digite um segredo com pelo menos {SECRET_LENGTH} caracteres."));
        if self.portuguese { pt } else { en }
    }

    /// Validates what the form cannot, and encrypts the secret.
    fn check(&self, data: &mut Record) -> Result<(), HookError> {
        let mut wrong: Vec<(&str, String)> = Vec::new();
        if let Some(why) = data.get("url").and_then(Value::as_str).and_then(|address| self.refusal(address)) {
            wrong.push(("url", why.to_owned()));
        }
        if let Some(keys) = data.get("screens").and_then(Value::as_str).map(split_keys) {
            let known = ptah::screen_keys();
            if let Some(key) = keys.iter().find(|key| !known.contains(key)) {
                wrong.push(("screens", if self.portuguese { format!("Não existe a tela \"{key}\".") } else { format!("There is no screen \"{key}\".") }));
            }
            data.insert("screens".into(), json!(keys.join(", ")));
        }
        let secret = data.get("secret").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        if secret.as_ref().is_some_and(|s| s.chars().count() < SECRET_LENGTH) {
            wrong.push(("secret", self.short_secret()));
        }
        if !wrong.is_empty() {
            return Err(HookError::fields(wrong));
        }
        if let Some(secret) = secret {
            data.insert("secret".into(), json!(crypt::encrypt_string(&secret).map_err(laravel::Error::from)?));
        }
        Ok(())
    }
}

static PLUGIN: OnceLock<Webhooks> = OnceLock::new();

pub(crate) fn plugin() -> &'static Webhooks {
    PLUGIN.get_or_init(Webhooks::new)
}

impl Plugin for Webhooks {
    fn name(&self) -> &str {
        "webhooks"
    }

    fn register(&self, r: &mut PluginRegistry<'_>) {
        let mut plugin = self.clone();
        plugin.portuguese = r.locale() == "pt_BR";
        let hooks = Screen::new("ptah-webhooks", HOOKS)
            .page("/ptah-webhooks")
            .label("Webhooks")
            .icon("bx bx-broadcast")
            .hidden(&["secret"])
            .password_without_hash("secret")
            .gate(Administrators)
            .default_config(plugin.hooks_config())
            .hooks(Checks);
        let deliveries = Screen::new("ptah-webhook-deliveries", DELIVERIES)
            .page("/ptah-webhook-deliveries")
            .label(plugin.say("Webhook deliveries", "Entregas de webhooks"))
            .icon("bx bx-paper-plane")
            .gate(Administrators)
            .default_config(plugin.deliveries_config());
        let _ = PLUGIN.set(plugin);

        let app = r.app();
        app.discover(env!("CARGO_CRATE_NAME"));
        app.migrations().add(webhook_migrations());
        app.schedule().command("ptah:webhooks-send").every_minute();
        app.schedule().command("ptah:webhooks-prune").daily();
        r.screen(hooks);
        r.screen(deliveries);
        r.bulk_handler("WebhookDeliveries", SendAgain);
        r.on_record(Events);
    }
}

/// Opens the screens to who manages the application.
struct Administrators;

impl Gate for Administrators {
    fn allows<'a>(&'a self, request: &'a Request, _action: Action) -> GateFuture<'a> {
        Box::pin(ptah::can_manage_structure(request))
    }
}

impl Webhooks {
    fn hooks_config(&self) -> Value {
        let yes = |field: &str, label: &str| {
            json!({"colsNomeFisico": field, "colsNomeLogico": label, "colsTipo": "boolean", "colsRenderer": "boolean", "colsDefaultValue": "1", "colsIsFilterable": true})
        };
        json!({
            "displayName": "Webhooks", "displayNameSingular": "Webhook",
            "cols": [
                {"colsNomeFisico": "name", "colsNomeLogico": self.say("Name", "Nome"), "colsRequired": true, "colsIsFilterable": true, "colsValidations": ["maxLength:120"]},
                {"colsNomeFisico": "url", "colsNomeLogico": self.say("Address", "Endereço"), "colsRequired": true, "colsIsFilterable": true,
                    "colsPlaceholder": "https://", "colsValidations": ["url", "maxLength:500"]},
                {"colsNomeFisico": "screens", "colsNomeLogico": self.say("Screens", "Telas"), "colsIsFilterable": true,
                    "colsHelpText": self.say("The keys of the screens, with commas. Empty: every screen.", "As chaves das telas, com vírgulas. Vazio: todas as telas.")},
                yes("on_created", self.say("Created", "Criação")),
                yes("on_updated", self.say("Updated", "Alteração")),
                yes("on_deleted", self.say("Deleted or restored", "Exclusão ou restauração")),
                {"colsNomeFisico": "secret", "colsNomeLogico": self.say("Secret", "Segredo"), "colsTipo": "password", "colsVisibleList": false,
                    "colsHelpText": self.say("Signs each delivery: 16 characters or more. Keep a copy: it is not shown again. In an edit, empty keeps the current one.",
                        "Assina cada entrega: 16 caracteres ou mais. Guarde uma cópia: ele não aparece de novo. Na edição, vazio mantém o atual.")},
                yes("is_active", self.say("Active", "Ativo")),
            ],
        })
    }

    fn deliveries_config(&self) -> Value {
        let seen = |field: &str, label: &str, kind: &str, more: Value| {
            let mut column = json!({"colsNomeFisico": field, "colsNomeLogico": label, "colsTipo": kind, "colsReadonly": true, "colsIsFilterable": true});
            if let (Some(column), Value::Object(more)) = (column.as_object_mut(), more) {
                column.extend(more);
            }
            column
        };
        let options = |list: &[(&str, &str, &str)]| -> Map<String, Value> { list.iter().map(|(en, pt, value)| (self.say(en, pt).to_owned(), json!(value))).collect() };
        let event = json!({
            "colsSelect": options(&[("Created", "Criado", "created"), ("Updated", "Alterado", "updated"), ("Deleted", "Excluído", "deleted"),
                ("Restored", "Restaurado", "restored"), ("Deleted for good", "Excluído de vez", "force_deleted")]),
            "colsSelectOrder": ["created", "updated", "deleted", "restored", "force_deleted"],
        });
        let status = json!({
            "colsSelect": options(&[("Waiting", "Esperando", "waiting"), ("Sending", "Enviando", "sending"), ("Sent", "Enviada", "sent"), ("Failed", "Falhou", "failed")]),
            "colsRenderer": "badge",
            "colsRendererBadges": [{"value": "waiting", "color": "yellow"}, {"value": "sending", "color": "blue"}, {"value": "sent", "color": "green"}, {"value": "failed", "color": "red"}],
        });
        let webhook = json!({"colsRelacao": "webhook", "colsRelacaoExibe": "name", "colsSDModel": HOOKS, "colsSDLabel": "name"});
        let moment = json!({"colsRenderer": "datetime"});
        let form_only = json!({"colsVisibleList": false});
        json!({
            "displayName": self.say("Webhook deliveries", "Entregas de webhooks"), "displayNameSingular": self.say("Delivery", "Entrega"),
            "cols": [
                seen("id", "ID", "number", Value::Null),
                seen("webhook_id", "Webhook", "searchdropdown", webhook),
                seen("event", self.say("Event", "Evento"), "select", event),
                seen("screen", self.say("Screen", "Tela"), "text", Value::Null),
                seen("record_id", self.say("Record", "Registro"), "text", Value::Null),
                seen("status", "Status", "select", status),
                seen("attempts", self.say("Attempts", "Tentativas"), "number", Value::Null),
                seen("response_code", self.say("Answer", "Resposta"), "number", Value::Null),
                seen("next_attempt_at", self.say("Next attempt", "Próxima tentativa"), "datetime", moment.clone()),
                seen("created_at", self.say("Created at", "Criada em"), "datetime", moment),
                seen("response", self.say("Text of the answer", "Texto da resposta"), "textarea", form_only.clone()),
                seen("body", self.say("Body", "Corpo"), "textarea", form_only),
            ],
            "relations": {"webhook": {"table": HOOKS, "foreignKey": "webhook_id"}},
            "permissions": {"showCreateButton": false, "showDeleteButton": false, "showTrashButton": false},
            "bulkActions": [{"action": "send-again", "method": "WebhookDeliveries@send-again", "label": self.say("Send again", "Enviar de novo"), "icon": "bx bx-refresh"}],
        })
    }
}

struct Checks;

impl CrudHooks for Checks {
    fn before_create<'a>(&'a self, _ctx: &'a HookContext<'a>, data: &'a mut Record) -> HookFuture<'a> {
        Box::pin(async move {
            if data.get("secret").and_then(Value::as_str).is_none_or(str::is_empty) {
                return Err(HookError::fields([("secret", plugin().short_secret())]));
            }
            plugin().check(data)
        })
    }

    fn before_update<'a>(&'a self, _ctx: &'a HookContext<'a>, data: &'a mut Record, _record: &'a Record) -> HookFuture<'a> {
        Box::pin(async move { plugin().check(data) })
    }
}

fn split_keys(text: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for key in text.split(',').map(str::trim).filter(|k| !k.is_empty()) {
        if !keys.iter().any(|k| k == key) {
            keys.push(key.to_owned());
        }
    }
    keys
}

pub(crate) fn at(time: Timestamp) -> db::Value<'static> {
    db::Value::Timestamp(Some(time))
}

pub(crate) fn whole(row: &Map<String, Value>, field: &str) -> Option<i64> {
    match row.get(field)? {
        Value::String(text) => text.parse().ok(),
        value => value.as_i64(),
    }
}

/// Stores a delivery for each webhook that wants the event, in the transaction of the record.
struct Events;

impl RecordListener for Events {
    fn written<'a>(&'a self, ev: &'a RecordEvent) -> PluginFuture<'a> {
        Box::pin(written(ev))
    }
}

async fn written(ev: &RecordEvent) -> laravel::Result<()> {
    let column = match ev.name {
        "created" => "on_created",
        "updated" => "on_updated",
        "deleted" | "restored" | "force_deleted" => "on_deleted",
        _ => return Ok(()),
    };
    if ev.table == HOOKS || ev.table == DELIVERIES {
        return Ok(());
    }
    // The company of the record and, without one, the active company.
    let company = ev.after.as_ref().or(ev.before.as_ref()).and_then(|record| whole(record, "company_id")).or(ev.company);
    let hooks = db::table(HOOKS)
        .select(["id", "company_id", "screens"])
        .filter(col("is_active").eq(true) & col(column).eq(true) & col("deleted_at").is_null())
        .order_by(col("id").asc())
        .get::<JsonRow>()
        .await?;
    let wanted: Vec<&Map<String, Value>> = hooks
        .iter()
        .map(|JsonRow(hook)| hook)
        .filter(|hook| {
            let keys = split_keys(hook.get("screens").and_then(Value::as_str).unwrap_or_default());
            whole(hook, "company_id").is_none_or(|own| Some(own) == company) && (keys.is_empty() || keys.contains(&ev.screen))
        })
        .collect();
    if wanted.is_empty() {
        return Ok(());
    }

    let now = laravel::now().timestamp();
    let body = json!({
        "event": ev.name, "screen": ev.screen, "record_id": ev.id, "company_id": company, "user_id": ev.user.map(|id| id.to_string()),
        "before": ev.before, "after": ev.after, "changes": ev.changes, "occurred_at": now.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
    })
    .to_string();
    let mut ids = Vec::new();
    for hook in wanted {
        let values = Values::new()
            .set("webhook_id", whole(hook, "id").unwrap_or_default())
            .set("company_id", db::Value::BigInteger(whole(hook, "company_id")))
            .set("event", ev.name)
            .set("screen", ev.screen.clone())
            .set("record_id", ev.id.clone())
            .set("body", body.clone())
            .set("status", "waiting")
            .set("attempts", 0)
            .set("next_attempt_at", at(now))
            .set("created_at", at(now))
            .set("updated_at", at(now));
        ids.push(db::table(DELIVERIES).insert_get_id(values, "id").await?);
    }
    db::after_commit(move || deliver::enqueue(ids)).await
}

/// Puts the chosen deliveries back in the queue.
struct SendAgain;

impl BulkActionHandler for SendAgain {
    fn handle<'a>(&'a self, ids: &'a [Value], _screen: &'a str, _key: &'a str) -> BulkFuture<'a> {
        Box::pin(async move {
            let now = laravel::now().timestamp();
            let mut again = Vec::new();
            for id in ids.iter().filter_map(|id| id.as_i64().or_else(|| id.as_str()?.parse().ok())) {
                let changed = db::table(DELIVERIES)
                    .filter(col("id").eq(id) & col("status").is_in(["sent", "failed"]))
                    .update(Values::new().set("status", "waiting").set("attempts", 0).set("next_attempt_at", at(now)).set("updated_at", at(now)))
                    .await?;
                if changed > 0 {
                    again.push(id);
                }
            }
            db::after_commit(move || deliver::enqueue(again)).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_of_screens() {
        assert_eq!(split_keys(" orders ,, places,orders"), ["orders", "places"]);
        assert!(split_keys(" , ").is_empty());
    }
}
