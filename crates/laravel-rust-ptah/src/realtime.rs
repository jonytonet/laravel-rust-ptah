//! Tempo real por tela (F4-A): o `BroadcastListener` do PHP — o ouvinte do Echo que a tela registra
//! pela chave `broadcast` da config — e as pecas do lado do servidor.
//!
//! ```json
//! "broadcast": { "enabled": true, "type": "private", "perCompany": true, "channel": null, "event": null }
//! ```
//!
//! - `schema.broadcast` descreve o ouvinte (`{type, channel, event}`) e a tela do @ptah-ui/kit recarrega
//!   a lista (com as permissoes e o escopo de quem ve) quando o evento chega. Sem `window.Echo` no
//!   navegador, nada e ouvido.
//! - Canal padrao `page-{model-em-kebab}-observer` (`.{empresa}` com `perCompany`), evento padrao
//!   `.page{Model}Observer`. No Rust nao ha classe de model: o model e a tabela no singular
//!   (`tickets` → `Ticket`, `order_items` → `OrderItem`); `broadcast.model` (extensao) nomeia direto.
//! - Como no PHP, o motor NAO dispara evento sozinho: quem diz "mudou" e o app (no PHP, o Observer
//!   do model). Do Rust: `ptah::screen_changed(&request, "tickets")` (num `CrudHooks::after_*`, num
//!   job...) dispara `ptah::PtahScreenChanged` no canal da tela — o payload e vazio, sempre.
//! - `ptah::crud_channels(channel)` no `src/routes/channels.rs` autoriza os canais PRIVADOS padrao das
//!   telas registradas: so quem le a tela, e so a empresa ativa (`perCompany`). Canal com nome
//!   proprio ou `presence`: o app registra o dele.

use laravel::broadcast::{Broadcast, Channel, Channels};
use laravel::event::Event;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::config::{ScreenConfig, scalar_text};

/// `BroadcastListener::TYPES`.
const TYPES: [&str; 3] = ["public", "private", "presence"];

fn settings(cfg: &ScreenConfig) -> Option<&Map<String, Value>> {
    cfg.key("broadcast").and_then(Value::as_object)
}

fn filled(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).filter(|v| crate::render::php_truthy(v)).map(scalar_text).filter(|s| !s.is_empty())
}

/// `Product`: `broadcast.model`, senao a tabela no singular em StudlyCase.
pub(crate) fn model_name(cfg: &ScreenConfig) -> String {
    if let Some(model) = settings(cfg).and_then(|b| filled(b, "model")) {
        return model.rsplit(['\\', '/']).next().unwrap_or_default().to_owned();
    }
    let singular = crate::relations::singular(&cfg.table);
    singular.split('_').filter(|p| !p.is_empty()).map(crate::php::ucfirst).collect()
}

/// `Str::kebab`: `OrderItem` → `order-item`.
fn kebab(name: &str) -> String {
    crate::relations::to_snake(name).replace('_', "-")
}

/// `type`: o configurado; senao `private: true` → private; senao public.
pub(crate) fn kind(b: &Map<String, Value>) -> String {
    let wanted = b.get("type").map(scalar_text).filter(|s| !s.is_empty()).unwrap_or_else(|| if b.get("private").is_some_and(crate::render::php_truthy) { "private".into() } else { "public".into() });
    if TYPES.contains(&wanted.as_str()) { wanted } else { "public".into() }
}

/// O canal: `channel`, senao `page-{model}-observer`; com `perCompany`, `.{empresa}` no fim.
pub(crate) fn channel(cfg: &ScreenConfig, company: Option<i64>) -> String {
    let b = settings(cfg).cloned().unwrap_or_default();
    let base = filled(&b, "channel").unwrap_or_else(|| format!("page-{}-observer", kebab(&model_name(cfg))));
    match company.filter(|c| *c > 0) {
        Some(c) if b.get("perCompany").is_some_and(crate::render::php_truthy) => format!("{base}.{c}"),
        _ => base,
    }
}

/// O evento: `event`, senao `.page{Model}Observer` (o ponto: sem o namespace do app).
pub(crate) fn event_name(cfg: &ScreenConfig) -> String {
    settings(cfg).and_then(|b| filled(b, "event")).unwrap_or_else(|| format!(".page{}Observer", model_name(cfg)))
}

/// `schema.broadcast`: `{type, channel, event}`, ou null com o broadcast desligado.
pub(crate) fn describe(cfg: &ScreenConfig, company: Option<i64>) -> Value {
    let Some(b) = settings(cfg) else { return Value::Null };
    if !b.get("enabled").is_some_and(crate::render::php_truthy) {
        return Value::Null;
    }
    let channel = channel(cfg, company);
    let event = event_name(cfg);
    if channel.trim().is_empty() || event.trim().is_empty() || channel.contains(',') {
        return Value::Null;
    }
    json!({ "type": kind(b), "channel": channel.trim(), "event": event.trim() })
}

/// "Algo mudou nesta tela": o payload e vazio — quem recebe recarrega com as proprias permissoes.
#[derive(Event)]
#[event(broadcast)]
pub struct PtahScreenChanged {
    /// `public`, `private` ou `presence`.
    pub(crate) kind: String,
    pub(crate) channel: String,
    /// O nome do evento sem o ponto (o Echo ouve `.nome`).
    pub(crate) name: String,
}

impl Broadcast for PtahScreenChanged {
    fn broadcast_on(&self) -> laravel::Result<Vec<Channel>> {
        Ok(vec![match self.kind.as_str() {
            "private" => Channel::private(self.channel.clone())?,
            "presence" => Channel::presence(self.channel.clone())?,
            _ => Channel::public(self.channel.clone())?,
        }])
    }

    fn broadcast_as(&self) -> &str {
        &self.name
    }

    fn broadcast_with(&self) -> laravel::Result<Value> {
        Ok(json!({}))
    }
}

impl PtahScreenChanged {
    /// O evento do ouvinte que a tela descreve (None: o broadcast da tela esta desligado).
    pub(crate) fn for_screen(cfg: &ScreenConfig, company: Option<i64>) -> Option<Self> {
        let spec = describe(cfg, company);
        let kind = spec.get("type")?.as_str()?.to_owned();
        let channel = spec.get("channel")?.as_str()?.to_owned();
        let name = spec.get("event")?.as_str()?.trim_start_matches('.').to_owned();
        Some(Self { kind, channel, name })
    }
}

/// Dispara o "mudou" de uma tela no canal que ela ouve (a empresa ativa deste pedido). Sem
/// `broadcast.enabled` na config, nada acontece; uma falha do broadcast so vai ao log.
pub async fn screen_changed(request: &Request, screen: &str) -> laravel::Result<()> {
    let Some(found) = crate::screens::resolve(screen, request).await? else { return Ok(()) };
    let Some(cfg) = crate::config::load(&found).await? else { return Ok(()) };
    let company = crate::company::current(request).await?;
    if let Some(event) = PtahScreenChanged::for_screen(&cfg, company) {
        if let Err(error) = event.dispatch().await {
            tracing::warn!(screen, %error, "[Ptah] Failed to broadcast screen change");
        }
    }
    Ok(())
}

/// Os canais privados padrao das telas registradas (`page-{model}-observer` e `.{empresa}`), no
/// `src/routes/channels.rs` do app: `ptah::crud_channels(channel);`. Assina quem le a tela; com
/// empresa no canal, so a empresa ativa de quem assina.
pub fn crud_channels(channel: &mut Channels) {
    let mut seen: Vec<String> = Vec::new();
    for screen in crate::screens::all() {
        let probe = crate::config::build(&screen, &[], Value::Null);
        let base = format!("page-{}-observer", kebab(&model_name(&probe)));
        if seen.contains(&base) {
            continue;
        }
        seen.push(base.clone());
        let key = screen.key.clone();
        let whole = key.clone();
        channel.private(&base, move |request: Request| {
            let key = whole.clone();
            async move { authorize(&key, None, &request).await }
        });
        channel.private(&format!("{base}.{{company}}"), move |Params(company): Params<String>, request: Request| {
            let key = key.clone();
            async move { authorize(&key, Some(company), &request).await }
        });
    }
}

/// Le a tela (gate + RBAC) e, com empresa no canal, ela e a ativa.
async fn authorize(screen: &str, company: Option<String>, request: &Request) -> laravel::Result<bool> {
    if crate::permission::service::user_of(request).await?.is_none() {
        return Ok(false);
    }
    let Some(found) = crate::screens::find(screen) else { return Ok(false) };
    if !crate::gate::can(&found, request, crate::gate::Action::Read).await? {
        return Ok(false);
    }
    Ok(channel_company_allows(company.as_deref(), crate::company::current(request).await?))
}

/// O canal sem empresa sempre; com empresa, so a ativa.
pub(crate) fn channel_company_allows(channel: Option<&str>, active: Option<i64>) -> bool {
    match channel {
        None => true,
        Some(c) => c.trim().parse::<i64>().ok().is_some_and(|c| Some(c) == active),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(table: &str, broadcast: Value) -> ScreenConfig {
        crate::config::build(&crate::screens::Screen::new(table, table), &[], json!({ "broadcast": broadcast }))
    }

    #[test]
    fn ouvinte_como_o_broadcast_listener() {
        // BroadcastListenerTest: key_defaults / per_company / private_and_presence / describe
        assert_eq!(describe(&cfg("tickets", json!({"enabled": false})), Some(3)), Value::Null);
        assert_eq!(describe(&cfg("tickets", Value::Null), Some(3)), Value::Null);
        assert_eq!(describe(&cfg("tickets", json!({"enabled": true})), Some(3)), json!({"type": "public", "channel": "page-ticket-observer", "event": ".pageTicketObserver"}));
        assert_eq!(
            describe(&cfg("order_items", json!({"enabled": true, "type": "private", "perCompany": true})), Some(3)),
            json!({"type": "private", "channel": "page-order-item-observer.3", "event": ".pageOrderItemObserver"})
        );
        assert_eq!(describe(&cfg("categories", json!({"enabled": true, "private": true})), None)["channel"], json!("page-category-observer"));
        assert_eq!(describe(&cfg("categories", json!({"enabled": true, "private": true})), None)["type"], json!("private"), "o legado `private`");
        assert_eq!(describe(&cfg("t", json!({"enabled": true, "type": "presence", "channel": "sala", "event": "Mudou"})), Some(0)), json!({"type": "presence", "channel": "sala", "event": "Mudou"}));
        assert_eq!(describe(&cfg("t", json!({"enabled": true, "type": "weird"})), None)["type"], json!("public"));
        assert_eq!(describe(&cfg("ptah_spike_products", json!({"enabled": true, "model": "App\\Models\\Product"})), None)["channel"], json!("page-product-observer"));
    }

    #[test]
    fn evento_sem_dados() {
        // O evento so diz "mudou": nunca um dado do registro no canal (a chave vai no JS da pagina).
        let event = PtahScreenChanged::for_screen(&cfg("tickets", json!({"enabled": true, "type": "private", "perCompany": true})), Some(5)).unwrap();
        assert_eq!(event.broadcast_as(), "pageTicketObserver");
        assert_eq!(event.broadcast_with().unwrap(), json!({}));
        let channels = event.broadcast_on().unwrap();
        assert!(format!("{:?}", channels[0]).contains("page-ticket-observer.5"), "{:?}", channels[0]);
        assert!(format!("{:?}", channels[0]).to_ascii_lowercase().contains("private"), "{:?}", channels[0]);
        assert!(PtahScreenChanged::for_screen(&cfg("tickets", json!({"enabled": false})), Some(5)).is_none());
    }

    #[test]
    fn canal_da_empresa_ativa() {
        assert!(channel_company_allows(None, None));
        assert!(channel_company_allows(Some("3"), Some(3)));
        assert!(!channel_company_allows(Some("4"), Some(3)), "outra empresa");
        assert!(!channel_company_allows(Some("3"), None));
        assert!(!channel_company_allows(Some("x"), Some(3)));
    }
}
