//! The checks of the plugin. The schedule is not here: it is a line of the table that only a
//! scheduled run brings up to date.

use std::pin::Pin;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use laravel::cache;
use laravel::config::app::Environment;
use laravel::config::queue::{ConnectionConfig, FailedJobs};
use laravel::db::{self, col};
use laravel::http::client::reqwest;
use laravel::storage;
use laravel::time::ToSpan;
use x509_parser::prelude::{FromDer, X509Certificate};

use crate::{Answer, Health, LATE, Wrong, ago};

const SLOW_DATABASE: Duration = Duration::from_millis(500);
/// The percent of the disk.
const LEAST_FREE: f64 = 10.0;
const CERTIFICATE_DAYS: i64 = 15;
const WEBHOOKS: &str = "ptah_webhook_deliveries";
const DAY: i64 = 24 * 60;

type Found = Result<Answer, Wrong>;
type Run<'a> = Pin<Box<dyn Future<Output = Found> + Send + 'a>>;

fn well(value: impl Into<String>, text: impl Into<String>) -> Found {
    Ok(Answer { value: value.into(), text: text.into() })
}

fn problem(value: impl Into<String>, text: impl Into<String>) -> Found {
    Err(Wrong::Problem(Answer { value: value.into(), text: text.into() }))
}

/// Puts the values in the `{}` of a text.
fn fill(text: &str, values: &[&dyn std::fmt::Display]) -> String {
    values.iter().fold(text.to_owned(), |text, value| text.replacen("{}", &value.to_string(), 1))
}

/// A text that changes at each run.
fn mark() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    format!("{now:x}-{:x}", std::process::id())
}

impl Health {
    pub(crate) fn own(&self) -> Vec<(&'static str, &str, &'static str, Run<'_>)> {
        vec![
            ("database", self.say("Database", "Banco de dados"), "bx bx-data", Box::pin(self.database())),
            ("queue", self.say("Queue", "Fila"), "bx bx-list-ul", Box::pin(self.queue())),
            ("disk", self.say("Disk space", "Espaço em disco"), "bx bx-hdd", Box::pin(async { self.disk() })),
            ("storage", self.say("Files", "Arquivos"), "bx bx-file", Box::pin(self.storage())),
            ("cache", "Cache", "bx bx-chip", Box::pin(self.cache())),
            ("migrations", self.say("Migrations", "Migrações"), "bx bx-git-branch", Box::pin(async { self.pending(&ptah::pending_migrations().await?) })),
            ("debug", self.say("Debug mode", "Modo debug"), "bx bx-bug", Box::pin(async { self.debug() })),
            ("certificate", self.say("Certificate", "Certificado"), "bx bx-lock-alt", Box::pin(self.certificate())),
            ("webhooks", "Webhooks", "bx bx-broadcast", Box::pin(self.webhooks())),
        ]
    }

    async fn database(&self) -> Found {
        // The first one may open the connection, which is not what a page waits for.
        db::query!("SELECT 1").select().await?;
        let started = Instant::now();
        db::query!("SELECT 1").select().await?;
        let took = started.elapsed();
        let value = format!("{} ms", took.as_millis());
        if took > SLOW_DATABASE {
            return problem(value, fill(self.say("It took {} ms to answer.", "Levou {} ms para responder."), &[&took.as_millis()]));
        }
        well(value, fill(self.say("It answered in {} ms.", "Respondeu em {} ms."), &[&took.as_millis()]))
    }

    async fn queue(&self) -> Found {
        let config = &laravel::config().queue;
        let mut waiting = 0;
        let (mut value, mut text) = ("0", self.say("No job is late.", "Nenhuma tarefa atrasada."));
        match config.connections.get(&config.default) {
            Some(ConnectionConfig::Sync | ConnectionConfig::Discard) => {
                (value, text) = ("–", self.say("This connection keeps no jobs.", "Esta conexão não guarda tarefas."));
            }
            Some(ConnectionConfig::Database(own)) => {
                // By the time a job could start: the framework tells when it was sent, and a delayed
                // job is not late.
                let mut jobs = db::table(own.table.clone());
                if let Some(name) = &own.connection {
                    jobs = jobs.connection(name.clone());
                }
                waiting = jobs.filter(col("reserved_at").is_null() & col("available_at").lt(ago(LATE)?)).count().await?;
            }
            _ => {
                let manager = laravel::queue::manager();
                let queue = config.connections.get(&config.default).map_or("default", ConnectionConfig::queue);
                let limit = laravel::now().checked_sub(LATE.minutes())?.timestamp();
                match manager.sizes(&config.default, queue).await? {
                    Some(sizes) if sizes.pending == 0 => {}
                    Some(sizes) if sizes.oldest_pending.is_some() => {
                        if sizes.oldest_pending.is_some_and(|oldest| oldest < limit) {
                            waiting = sizes.pending.try_into().unwrap_or_default();
                        }
                    }
                    _ => {
                        (value, text) =
                            ("–", self.say("This connection does not tell for how long a job waits.", "Esta conexão não informa há quanto tempo uma tarefa espera."));
                    }
                }
            }
        }
        let mut wrong = Vec::new();
        let mut total = waiting;
        if waiting > 0 {
            wrong.push(fill(
                self.say("{} waiting for more than 10 minutes: is the worker on?", "{} esperando há mais de 10 minutos: o worker está ligado?"),
                &[&waiting],
            ));
        }
        if let FailedJobs::Database(own) = &config.failed {
            let mut failed = db::table(own.table.clone());
            let connection = match &own.connection {
                Some(name) => {
                    failed = failed.connection(name.clone());
                    db::connection(name)?
                }
                None => db::default_connection()?,
            };
            if connection.schema().has_table(&own.table).await? {
                let count = failed.filter(col("failed_at").ge(ago(DAY)?)).count().await?;
                if count > 0 {
                    total += count;
                    wrong.push(fill(self.say("{} failed in the last 24 hours.", "{} com falha nas últimas 24 horas."), &[&count]));
                }
            }
        }
        if wrong.is_empty() { well(value, text) } else { problem(total.to_string(), wrong.join(" ")) }
    }

    fn disk(&self) -> Found {
        let app = &laravel::config().app;
        let path = Some(app.storage_path("")).filter(|path| path.exists()).unwrap_or_else(|| app.base_path.clone());
        self.room(fs4::available_space(&path)?, fs4::total_space(&path)?)
    }

    /// How much of the disk is free.
    fn room(&self, free: u64, total: u64) -> Found {
        let percent = if total > 0 { free as f64 * 100.0 / total as f64 } else { 0.0 };
        let text = fill(self.say("{} GB free, {}% of the disk.", "{} GB livres, {}% do disco."), &[&(free >> 30), &percent.floor()]);
        let value = format!("{} GB", free >> 30);
        if percent < LEAST_FREE { problem(value, text) } else { well(value, text) }
    }

    async fn storage(&self) -> Found {
        let mark = mark();
        let path = format!("ptah-health-{mark}.txt");
        let disk = storage::default_disk()?;
        disk.put(&path, mark.clone()).await?;
        let read = disk.get(&path).await;
        disk.delete(&path).await?;
        if read?.as_ref() != mark.as_bytes() {
            return problem("", self.say("A file came back different.", "Um arquivo voltou diferente."));
        }
        well("", self.say("A file was written, read, and deleted.", "Um arquivo foi gravado, lido e apagado."))
    }

    async fn cache(&self) -> Found {
        let mark = mark();
        let key = format!("ptah.health.{mark}");
        cache::put(&key, &mark, 1.minutes()).await?;
        if cache::pull::<String>(&key).await?.as_ref() != Some(&mark) {
            return problem("", self.say("What was written did not come back.", "O que foi gravado não voltou."));
        }
        well("", self.say("A value was written and read.", "Um valor foi gravado e lido."))
    }

    fn pending(&self, names: &[String]) -> Found {
        if names.is_empty() {
            return well("0", self.say("All of them ran.", "Todas rodaram."));
        }
        let more = if names.len() > 3 { "..." } else { "" };
        let first = names[..names.len().min(3)].join(", ");
        problem(names.len().to_string(), fill(self.say("{} to run: {}{}", "{} por rodar: {}{}"), &[&names.len(), &first, &more]))
    }

    fn debug(&self) -> Found {
        let app = &laravel::config().app;
        if !app.debug {
            return well(self.say("Off", "Desligado"), self.say("An error page shows no details.", "Uma página de erro não mostra detalhes."));
        }
        let on = self.say("On", "Ligado");
        if matches!(app.env, Environment::Production) {
            return problem(
                on,
                self.say("APP_DEBUG is on in production: an error page shows data and code.", "APP_DEBUG está ligado em produção: uma página de erro mostra dados e código."),
            );
        }
        well(on, self.say("It is on, outside of production.", "Está ligado, fora de produção."))
    }

    async fn certificate(&self) -> Found {
        let address = laravel::config().app.url.to_string();
        let Some(url) = reqwest::Url::parse(&address).ok().filter(|url| url.scheme() == "https") else {
            return well("–", self.say("APP_URL does not use https.", "APP_URL não usa https."));
        };
        let refused = || problem("", self.say("It was not accepted, or the address did not answer.", "Não foi aceito, ou o endereço não respondeu."));
        // Only the certificate matters: neither a redirect nor the answer of the page.
        let client = reqwest::Client::builder().tls_info(true).no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(5)).build()?;
        let Ok(answer) = client.head(url).send().await else { return refused() };
        let Some(certificate) = answer.extensions().get::<reqwest::tls::TlsInfo>().and_then(|info| info.peer_certificate()) else { return refused() };
        let Ok((_, certificate)) = X509Certificate::from_der(certificate) else { return refused() };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        self.expires(certificate.validity().not_after.timestamp(), now.try_into().unwrap_or_default())
    }

    fn expires(&self, end: i64, now: i64) -> Found {
        let days = (end - now) / 86400;
        let text = fill(self.say("It expires in {} days.", "Vence em {} dias."), &[&days]);
        let value = fill(self.say("{} days", "{} dias"), &[&days]);
        if days < CERTIFICATE_DAYS { problem(value, text) } else { well(value, text) }
    }

    async fn webhooks(&self) -> Found {
        if !db::default_connection()?.schema().has_table(WEBHOOKS).await? {
            return well("–", self.say("The plugin ptah-webhooks is not in use.", "O plugin ptah-webhooks não está em uso."));
        }
        let failed = db::table(WEBHOOKS).filter(col("status").eq("failed") & col("updated_at").ge(ago(DAY)?)).count().await?;
        if failed > 0 {
            return problem(failed.to_string(), fill(self.say("Deliveries that failed in the last 24 hours: {}.", "Entregas com falha nas últimas 24 horas: {}."), &[&failed]));
        }
        well("0", self.say("No delivery failed in the last 24 hours.", "Nenhuma entrega com falha nas últimas 24 horas."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(found: Found) -> (String, bool) {
        match found {
            Ok(found) => (found.text, false),
            Err(Wrong::Problem(found)) => (found.text, true),
            Err(Wrong::Error(error)) => panic!("{error}"),
        }
    }

    #[test]
    fn texts() {
        let p = Health::new();
        let gb = |n: u64| n << 30;
        assert_eq!(text(p.room(gb(50), gb(100))), ("50 GB free, 50% of the disk.".into(), false));
        assert_eq!(text(p.room(gb(10), gb(100))), ("10 GB free, 10% of the disk.".into(), false));
        assert_eq!(text(p.room(gb(9), gb(100))), ("9 GB free, 9% of the disk.".into(), true));
        assert_eq!(text(p.expires(15 * 86400 + 60, 0)), ("It expires in 15 days.".into(), false));
        assert_eq!(text(p.expires(15 * 86400 - 60, 0)), ("It expires in 14 days.".into(), true));
        let names = ["a", "b", "c", "d"].map(String::from);
        assert_eq!(text(p.pending(&names)), ("4 to run: a, b, c...".into(), true));
        assert_eq!(text(p.pending(&[])), ("All of them ran.".into(), false));
        let here = std::env::temp_dir();
        assert!(fs4::available_space(&here).unwrap() <= fs4::total_space(&here).unwrap());
    }
}
