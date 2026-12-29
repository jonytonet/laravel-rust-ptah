//! The attempts of a delivery: the job, and the commands of the schedule.

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use hmac::{Hmac, KeyInit, Mac};
use laravel::console::{Console, command};
use laravel::crypt;
use laravel::db::{self, Values, col};
use laravel::http::client::{self, reqwest};
use laravel::queue::{Queueable, job};
use laravel::time::ToSpan;
use ptah::{JsonRow, Notification};
use serde_json::{Map, Value};
use sha2::Sha256;

use crate::network::{Internet, is_public};
use crate::{DELIVERIES, HOOKS, at, plugin, whole};

/// How much of an answer is read, and how many letters of it are stored.
const ANSWER_SIZE: usize = 64 << 10;
const ANSWER_KEPT: usize = 500;
/// The minutes between the attempts: five attempts in all.
const WAITS: [i64; 4] = [1, 5, 30, 120];
/// The minutes a delivery may be "sending" before the process that sent it is taken for dead.
const LOST: i64 = 5;
/// For how long the command sends before it leaves the rest to the next minute.
const ROUND: Duration = Duration::from_secs(50);

fn mac(secret: &str, timestamp: &str, body: &[u8]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("a key of any size");
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    mac
}

/// The value of `X-Ptah-Signature`.
pub fn sign(secret: &str, timestamp: &str, body: &[u8]) -> String {
    let hex: String = mac(secret, timestamp, body).finalize().into_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    format!("sha256={hex}")
}

/// A delivery came from who has the secret, in the last five minutes. `timestamp` and `signature`
/// are the headers `X-Ptah-Timestamp` and `X-Ptah-Signature`, and `body` the bytes of the request.
pub fn verify(secret: &str, timestamp: &str, signature: &str, body: &[u8]) -> bool {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let recent = timestamp.parse::<u64>().is_ok_and(|then| now.abs_diff(then) <= 300);
    let given: Option<Vec<u8>> = signature.strip_prefix("sha256=").filter(|hex| hex.is_ascii()).map(|hex| {
        hex.as_bytes().chunks(2).filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()).collect()
    });
    recent && given.is_some_and(|given| mac(secret, timestamp, body).verify_slice(&given).is_ok())
}

/// The job of a delivery. It never fails: the delivery keeps its own attempts, and the schedule
/// makes the next one.
#[derive(Queueable)]
pub struct SendWebhook {
    pub delivery_id: i64,
}

#[job(name = "ptah.webhook", tries = 1, timeout = 1.minutes())]
impl SendWebhook {
    async fn handle(self) -> laravel::Result<()> {
        deliver(self.delivery_id).await.map(|_| ())
    }
}

/// Sends the deliveries in the queue. What does not get there waits for the schedule.
pub(crate) async fn enqueue(ids: Vec<i64>) -> laravel::Result<()> {
    for id in ids {
        if let Err(error) = (SendWebhook { delivery_id: id }).dispatch().await {
            tracing::warn!(delivery = id, %error, "ptah: a webhook delivery did not go to the queue, and waits for the schedule");
        }
    }
    Ok(())
}

/// Makes an attempt; true when the receiver accepted it. Of the ones that try the same delivery at
/// the same time, only one sends it.
async fn deliver(id: i64) -> laravel::Result<bool> {
    let now = laravel::now().timestamp();
    let claimed = db::table(DELIVERIES)
        .filter(col("id").eq(id) & col("status").eq("waiting") & col("next_attempt_at").le(at(now)))
        .update(Values::new().set("status", "sending").set("attempts", db::raw!("attempts + 1")).set("updated_at", at(now)))
        .await?;
    if claimed == 0 {
        return Ok(false);
    }
    let Some(JsonRow(delivery)) = db::table(DELIVERIES).filter(col("id").eq(id)).first::<JsonRow>().await? else { return Ok(false) };
    let hook = db::table(HOOKS)
        .filter(col("id").eq(whole(&delivery, "webhook_id").unwrap_or_default()) & col("deleted_at").is_null() & col("is_active").eq(true))
        .first::<JsonRow>()
        .await?;
    let Some(JsonRow(hook)) = hook else {
        let why = plugin().say("The webhook is off or was deleted.", "O webhook está desligado ou foi excluído.");
        finish(id, "failed", None, why, None).await?;
        return Ok(false);
    };

    let (code, answer) = post(id, &delivery, &hook).await;
    if code.is_some_and(|code| (200..300).contains(&code)) {
        finish(id, "sent", code, &answer, None).await?;
        return Ok(true);
    }
    let attempts = usize::try_from(whole(&delivery, "attempts").unwrap_or(1)).unwrap_or(1).max(1);
    if let Some(minutes) = WAITS.get(attempts - 1) {
        finish(id, "waiting", code, &answer, Some(*minutes)).await?;
        return Ok(false);
    }
    finish(id, "failed", code, &answer, None).await?;
    if let Err(error) = warn(&hook).await {
        tracing::warn!(webhook = whole(&hook, "id"), %error, "ptah: nobody was told about a webhook that failed");
    }
    Ok(false)
}

async fn finish(id: i64, status: &str, code: Option<i64>, answer: &str, wait: Option<i64>) -> laravel::Result<()> {
    let now = laravel::now();
    let next = match wait {
        Some(minutes) => Some(now.checked_add(minutes.minutes())?.timestamp()),
        None => None,
    };
    let answer: String = answer.chars().filter(|c| *c != '\0').take(ANSWER_KEPT).collect();
    db::table(DELIVERIES)
        .filter(col("id").eq(id))
        .update(
            Values::new()
                .set("status", status.to_owned())
                .set("response_code", db::Value::BigInteger(code))
                .set("response", answer.trim().to_owned())
                .set("next_attempt_at", db::Value::Timestamp(next))
                .set("updated_at", at(now.timestamp())),
        )
        .await?;
    Ok(())
}

/// Tells the MASTERs, once a day for each webhook.
async fn warn(hook: &Map<String, Value>) -> laravel::Result<()> {
    let address = hook.get("url").and_then(Value::as_str).unwrap_or_default();
    let host = reqwest::Url::parse(address).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| address.to_owned());
    let plugin = plugin();
    let notice = Notification::new(plugin.say("A webhook delivery failed", "Uma entrega de webhook falhou"))
        .kind("danger")
        .category("webhooks")
        .icon("bx bx-broadcast")
        .url("/ptah-webhook-deliveries")
        .body(format!("{host} {}", plugin.say("did not accept it after 5 attempts.", "não aceitou depois de 5 tentativas.")))
        .action_label(plugin.say("See the deliveries", "Ver as entregas"))
        .dedupe_key(format!("webhooks:{}:{}", whole(hook, "id").unwrap_or_default(), laravel::now().timestamp().strftime("%Y-%m-%d")))
        .company(whole(hook, "company_id"));
    ptah::notify_masters(notice).await?;
    Ok(())
}

/// Sends the delivery. The code is None when nobody answered.
async fn post(id: i64, delivery: &Map<String, Value>, hook: &Map<String, Value>) -> (Option<i64>, String) {
    let plugin = plugin();
    let text = |row: &Map<String, Value>, field: &str| row.get(field).and_then(Value::as_str).unwrap_or_default().to_owned();
    let address = text(hook, "url");
    if let Some(why) = plugin.refusal(&address) {
        return (None, why.to_owned());
    }
    let internal = || (None, plugin.say("Refused: the address is in the internal network.", "Recusado: o endereço é da rede interna.").to_owned());
    let Ok(secret) = crypt::decrypt_string(&text(hook, "secret")) else {
        let why = plugin.say("The secret cannot be read: APP_KEY changed. Type it again.", "O segredo não pode ser lido: a APP_KEY mudou. Digite-o de novo.");
        return (None, why.to_owned());
    };
    let host = reqwest::Url::parse(&address).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default();
    let open = plugin.open(&host);
    // An address written in numbers does not go through the resolver.
    if !open && host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok_and(|ip| !is_public(ip)) {
        return internal();
    }

    let refused = Arc::new(AtomicBool::new(false));
    let guard = Arc::clone(&refused);
    let body = text(delivery, "body");
    let timestamp = laravel::now().timestamp().as_second().to_string();
    let sent = client::post(address)
        // A proxy would hide the address of the receiver.
        .configure_transport(move |transport| {
            let transport = transport.redirect(reqwest::redirect::Policy::none()).no_proxy().connect_timeout(Duration::from_secs(5));
            if open { transport } else { transport.dns_resolver(Arc::new(Internet { refused: Arc::clone(&guard) })) }
        })
        .timeout(10.seconds())
        .total_timeout(10.seconds())
        .user_agent("ptah-webhooks")
        .header("X-Ptah-Event", text(delivery, "event"))
        .header("X-Ptah-Delivery", id.to_string())
        .header("X-Ptah-Timestamp", &timestamp)
        .header("X-Ptah-Signature", sign(&secret, &timestamp, body.as_bytes()))
        .body(body, "application/json")
        .stream()
        .await;
    match sent {
        Ok(response) => {
            let code = i64::from(response.status().as_u16());
            let mut answer = Vec::new();
            let mut chunks = response.chunks();
            while let Some(Ok(chunk)) = chunks.next().await {
                answer.extend_from_slice(&chunk);
                if answer.len() >= ANSWER_SIZE {
                    break;
                }
            }
            (Some(code), String::from_utf8_lossy(&answer).into_owned())
        }
        Err(_) if refused.load(Ordering::Relaxed) => internal(),
        Err(error) => {
            tracing::info!(delivery = id, %error, "ptah: a webhook did not answer");
            (None, plugin.say("No answer from the address.", "O endereço não respondeu.").to_owned())
        }
    }
}

/// Send the webhook deliveries that are waiting, and try again the ones that failed.
#[command("ptah:webhooks-send")]
pub async fn send_waiting(console: &mut Console) -> laravel::Result<()> {
    let started = Instant::now();
    let now = laravel::now();
    db::table(DELIVERIES)
        .filter(col("status").eq("sending") & col("updated_at").lt(at(now.checked_sub(LOST.minutes())?.timestamp())))
        .update(Values::new().set("status", "waiting").set("next_attempt_at", at(now.timestamp())).set("updated_at", at(now.timestamp())))
        .await?;
    let due = db::table(DELIVERIES)
        .select(["id"])
        .filter(col("status").eq("waiting") & col("next_attempt_at").le(at(now.timestamp())))
        .order_by(col("next_attempt_at").asc())
        .order_by(col("id").asc())
        .limit(1000)
        .get::<JsonRow>()
        .await?;
    let (mut sent, mut tried) = (0, 0);
    for JsonRow(row) in &due {
        if started.elapsed() > ROUND {
            break;
        }
        tried += 1;
        if deliver(whole(row, "id").unwrap_or_default()).await? {
            sent += 1;
        }
    }
    console.info(format!("{sent} deliveries sent, {} not accepted.", tried - sent));
    Ok(())
}

/// Delete the old webhook deliveries that were sent or failed.
#[command("ptah:webhooks-prune")]
pub async fn prune(
    /// Delete the deliveries of more than this many days ago (default: what the plugin keeps).
    #[arg(long)]
    days: Option<i64>,
    console: &mut Console,
) -> laravel::Result<()> {
    let days = days.filter(|days| *days > 0).unwrap_or(plugin().keep_days);
    let before = laravel::now().checked_sub((days * 24).hours())?.timestamp();
    let deleted = db::table(DELIVERIES).filter(col("status").is_in(["sent", "failed"]) & col("created_at").lt(at(before))).delete().await?;
    console.info(format!("Deleted {deleted} webhook deliveries."));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures() {
        // The same value as in the Go package.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs().to_string();
        let signature = sign("a secret of the shop", &now, b"{}");
        assert!(verify("a secret of the shop", &now, &signature, b"{}"));
        assert!(!verify("another", &now, &signature, b"{}"));
        assert!(!verify("a secret of the shop", &now, &signature, b"{ }"));
        assert!(!verify("a secret of the shop", "1", &sign("a secret of the shop", "1", b"{}"), b"{}"), "old");
        assert!(!verify("a secret of the shop", &now, "sha256=zz", b"{}"));
    }
}
