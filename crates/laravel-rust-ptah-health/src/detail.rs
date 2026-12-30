//! What a click on a card opens: the reason, what to do, what failed, and the problems of the last days.

use std::sync::LazyLock;

use laravel::config::queue::FailedJobs;
use laravel::db::{self, Values, col};
use laravel::time::Timestamp;
use ptah::{JsonRow, PanelDetail, PanelEvent, PanelItem, PanelList};
use regex::Regex;
use serde_json::Value;

use crate::checks::{DAY, WEBHOOKS};
use crate::panel::moment;
use crate::{CHECKS, EVENTS, Health, Outcome, ago, at, plugin, text};

/// For how many days a problem that is over stays in the detail.
const EVENT_DAYS: u32 = 30;
/// How many events, and how many failures, the detail shows.
const LISTED: u64 = 20;
const LINE_SIZE: usize = 300;

/// What an error may carry and nobody should read, not even on this screen, and what stays of it.
static SECRETS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (r"(://)[^\s/]*@", "${1}***@"),
        (r#"(?i)(authorization["']?\s*[:=]\s*).+"#, "${1}***"),
        (r"(?i)(\bbearer\s+)\S+", "${1}***"),
        (
            r#"(?i)([\w-]*(?:password|passwd|pwd|passphrase|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|credential)[\w-]*["']?\s*[:=]\s*)(?:"[^"]*"|'[^']*'|[^\s,;&)}]+)"#,
            "${1}***",
        ),
    ]
    .map(|(pattern, stays)| (Regex::new(pattern).expect("a valid pattern"), stays))
    .into()
});

/// Hides passwords and tokens in the text of an error.
pub(crate) fn safe(text: &str) -> String {
    SECRETS.iter().fold(text.to_owned(), |text, (pattern, stays)| pattern.replace_all(&text, *stays).into_owned())
}

/// The start of an error, without secrets.
pub(crate) fn first_line(text: &str) -> String {
    safe(text.replace('\0', "").trim().lines().next().unwrap_or_default().trim()).chars().take(LINE_SIZE).collect()
}

/// Keeps the problems of a check, with the start, the end, and the last reason of each.
pub(crate) async fn note(r: &Outcome, now: Timestamp) -> laravel::Result<()> {
    let open = || db::table(EVENTS).filter(col("name").eq(r.name.clone()) & col("ended_at").is_null());
    if !r.problem {
        open().update(Values::new().set("ended_at", at(now))).await?;
        return Ok(());
    }
    let reason = || Values::new().set("message", r.message.clone()).set("detail", r.detail.clone());
    if open().count().await? > 0 {
        open().update(reason()).await?;
        return Ok(());
    }
    let Some(JsonRow(line)) = db::table(CHECKS).filter(col("name").eq(r.name.clone())).first::<JsonRow>().await? else { return Ok(()) };
    let started = moment(&line, "changed_at").unwrap_or(now);
    if db::table(EVENTS).insert_or_ignore(reason().set("name", r.name.clone()).set("started_at", at(started))).await? == 0 {
        // It was over for less than a second, or another run was first.
        db::table(EVENTS).filter(col("name").eq(r.name.clone()) & col("started_at").eq(at(started))).update(reason().set("ended_at", db::Value::Timestamp(None))).await?;
    }
    Ok(())
}

/// Drops the problems that the detail no longer shows.
pub(crate) async fn forget() -> laravel::Result<()> {
    db::table(EVENTS).filter(col("ended_at").lt(ago(i64::from(EVENT_DAYS) * DAY)?)).delete().await?;
    Ok(())
}

pub(crate) async fn show(name: String) -> laravel::Result<Option<PanelDetail>> {
    let plugin = plugin();
    let Some(card) = crate::panel::show().await?.cards.into_iter().find(|c| c.key == name) else { return Ok(None) };
    let rows = db::table(EVENTS).filter(col("name").eq(name.clone())).order_by(col("started_at").desc()).limit(LISTED).get::<JsonRow>().await?;
    let events = rows
        .iter()
        .filter_map(|JsonRow(row)| Some(PanelEvent { from: moment(row, "started_at")?, to: moment(row, "ended_at"), text: text(row, "message"), detail: text(row, "detail") }))
        .collect();
    let list = match name.as_str() {
        "queue" => plugin.failed_jobs().await,
        "webhooks" => plugin.failed_deliveries().await,
        _ => Ok(None),
    };
    // The rest of the detail still helps.
    let list = list.unwrap_or_else(|error| {
        tracing::warn!(check = name, %error, "ptah: the failures of a health check did not load");
        None
    });
    Ok(Some(PanelDetail { card, help: plugin.what_to_do(&name), lists: list.into_iter().filter(|l| !l.items.is_empty()).collect(), events, days: EVENT_DAYS, runs: name != "schedule" }))
}

impl Health {
    async fn failed_jobs(&self) -> laravel::Result<Option<PanelList>> {
        let FailedJobs::Database(own) = &laravel::config().queue.failed else { return Ok(None) };
        let mut failed = db::table(own.table.clone());
        let connection = match &own.connection {
            Some(name) => {
                failed = failed.connection(name.clone());
                db::connection(name)?
            }
            None => db::default_connection()?,
        };
        if !connection.schema().has_table(&own.table).await? {
            return Ok(None);
        }
        let rows = failed.filter(col("failed_at").ge(ago(DAY)?)).order_by(col("id").desc()).limit(LISTED).get::<JsonRow>().await?;
        let items = rows.iter().map(|JsonRow(row)| {
            // The payload is JSON in a column of text.
            let job = serde_json::from_str::<Value>(&text(row, "payload")).ok().and_then(|payload| payload.get("job")?.as_str().map(str::to_owned));
            PanelItem { title: job.filter(|job| !job.is_empty()).unwrap_or_else(|| text(row, "queue")), detail: first_line(&text(row, "error")), at: moment(row, "failed_at") }
        });
        Ok(Some(PanelList { title: self.say("Jobs that failed", "Tarefas que falharam").to_owned(), items: items.collect() }))
    }

    async fn failed_deliveries(&self) -> laravel::Result<Option<PanelList>> {
        if !db::default_connection()?.schema().has_table(WEBHOOKS).await? {
            return Ok(None);
        }
        let rows = db::table(WEBHOOKS)
            .filter(col("status").eq("failed") & col("updated_at").ge(ago(DAY)?))
            .order_by(col("id").desc())
            .limit(LISTED)
            .get::<JsonRow>()
            .await?;
        let items = rows.iter().map(|JsonRow(row)| {
            let answer = first_line(&text(row, "response"));
            let detail = match row.get("response_code").and_then(Value::as_i64) {
                Some(code) => format!("HTTP {code} {answer}").trim().to_owned(),
                None => answer,
            };
            PanelItem { title: format!("{} #{}: {}", text(row, "screen"), text(row, "record_id"), text(row, "event")), detail, at: moment(row, "updated_at") }
        });
        Ok(Some(PanelList { title: self.say("Deliveries that failed", "Entregas que falharam").to_owned(), items: items.collect() }))
    }

    /// What to do about the problem of a check.
    fn what_to_do(&self, name: &str) -> String {
        if let Some((_, text)) = self.helps.iter().find(|(of, _)| of == name) {
            return text.clone();
        }
        match name {
            "database" => self.say("Look at the slow queries of that time, and at the load of the database server.", "Veja as consultas demoradas do horário e o uso do servidor do banco."),
            "queue" => self.say(
                "If jobs are waiting, start the worker: queue:work. If they failed, fix the cause and send them again: queue:retry.",
                "Se há tarefas esperando, ligue o worker: queue:work. Se falharam, corrija a causa e mande rodar de novo: queue:retry.",
            ),
            "schedule" => self.say("The cron of the server must call schedule:run every minute.", "O cron do servidor precisa chamar schedule:run a cada minuto."),
            "disk" => self.say("Delete old logs and exports, or make the disk larger.", "Apague logs e exportações antigas ou aumente o disco."),
            "storage" => self.say(
                "See whether the application may write in the folder storage, or the credentials of the disk in use.",
                "Confira se a aplicação pode gravar na pasta storage, ou as credenciais do disco em uso.",
            ),
            "cache" => self.say("See whether the cache service is on, and CACHE_STORE.", "Confira se o serviço de cache está ligado e o CACHE_STORE."),
            "migrations" => self.say("Run the command migrate after each deploy.", "Rode o comando migrate depois de cada publicação."),
            "debug" => self.say("In production, set APP_DEBUG=false.", "Em produção, use APP_DEBUG=false."),
            "certificate" => {
                self.say("Renew the certificate, and see whether the server opens the address of APP_URL.", "Renove o certificado e confira se o servidor abre o endereço de APP_URL.")
            }
            "webhooks" => self.say("Open the screen of the deliveries to see each answer and send it again.", "Abra a tela de entregas para ver cada resposta e enviar de novo."),
            _ => "",
        }
        .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets() {
        for (text, want) in [
            ("dial postgres://ana:s3cret@db:5432/x failed", "dial postgres://***@db:5432/x failed"),
            ("login: password=s3cret host=db", "login: password=*** host=db"),
            (r#"{"api_key": "s3cret", "id": 7}"#, r#"{"api_key": ***, "id": 7}"#),
            ("GET /x?access_token=s3cret&page=2", "GET /x?access_token=***&page=2"),
            ("Authorization: Basic s3cret==", "Authorization: ***"),
            ("sent with Bearer s3cret.s3cret", "sent with Bearer ***"),
            ("open storage/app/ptah-health.txt: permission denied", "open storage/app/ptah-health.txt: permission denied"),
            (r#"column "sales.region" does not exist"#, r#"column "sales.region" does not exist"#),
        ] {
            assert_eq!(safe(text), want);
        }
        assert_eq!(first_line("\n first \nsecond"), "first");
        assert_eq!(first_line(&"é".repeat(400)).chars().count(), LINE_SIZE);
    }

    #[test]
    fn helps() {
        let p = Health::new().check("erp", "ERP", || async { Ok(String::new()) }).help("erp", "Call the ERP team.").help("cache", "Restart it.");
        assert_eq!((p.what_to_do("erp").as_str(), p.what_to_do("cache").as_str()), ("Call the ERP team.", "Restart it."));
        assert!(crate::OWN.iter().all(|name| !Health::new().what_to_do(name).is_empty()));
    }
}
