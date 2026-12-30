//! Health checks for [laravel-rust-ptah](https://crates.io/crates/laravel-rust-ptah): the database,
//! the queue, the schedule, the disk, and more.
//!
//! ```ignore
//! PtahServiceProvider::new().plugin(ptah_health::Health::new())
//! ```
//!
//! It adds, for a MASTER, a screen with a card for each check and its last 24 hours, and a card on the
//! dashboard with how many have a problem. The schedule runs the checks every five minutes, and the MASTERs are
//! notified once when one goes wrong and once when it is back.
//!
//! The command `ptah:health` runs them now, and exits with an error when there is a problem, for the
//! monitoring of the server.

mod checks;
mod detail;
mod panel;

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use laravel::console::{Console, command};
use laravel::db::{self, Values, col};
use laravel::prelude::*;
use laravel::time::{Timestamp, ToSpan};
use ptah::{Action, Gate, GateFuture, JsonRow, Notification, Panel, Plugin, PluginRegistry, Screen, Widget};
use serde_json::{Map, Value, json};

pub(crate) const CHECKS: &str = "ptah_health_checks";
pub(crate) const HISTORY: &str = "ptah_health_history";
pub(crate) const EVENTS: &str = "ptah_health_events";
const MESSAGE_SIZE: usize = 500;
/// The minutes the schedule may be silent, and a job may wait.
pub(crate) const LATE: i64 = 10;
/// The checks of the plugin.
const OWN: [&str; 10] = ["database", "queue", "disk", "storage", "cache", "migrations", "debug", "certificate", "webhooks", "schedule"];

laravel::db::migrations!(fn health_migrations = "database/migrations");

type Ran = Pin<Box<dyn Future<Output = laravel::Result<String>> + Send>>;

#[derive(Clone)]
struct Check {
    name: String,
    label: String,
    run: Arc<dyn Fn() -> Ran + Send + Sync>,
}

/// The plugin.
#[derive(Clone, Default)]
pub struct Health {
    checks: Vec<Check>,
    skipped: Vec<String>,
    helps: Vec<(String, String)>,
    portuguese: bool,
}

impl std::fmt::Debug for Health {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.checks.iter().map(|c| c.name.as_str()).collect();
        f.debug_struct("Health").field("checks", &names).field("skipped", &self.skipped).finish_non_exhaustive()
    }
}

impl Health {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a check. Its name has lower case letters, digits, `-` and `_`, and `label` is what the
    /// screen shows. An error is a problem, and its text appears on the screen, as does the text of a
    /// check that is well. It has 10 seconds.
    ///
    /// ```ignore
    /// Health::new().check("erp", "ERP", || async {
    ///     erp::ping().await?;
    ///     Ok("Connected.".to_owned())
    /// })
    /// ```
    ///
    /// # Panics
    ///
    /// Panics when the name is invalid or already in use.
    #[must_use]
    pub fn check<F>(mut self, name: &str, label: &str, run: impl Fn() -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = laravel::Result<String>> + Send + 'static,
    {
        let valid = name.len() <= 60
            && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
        assert!(valid && !label.is_empty(), "health: the check \"{name}\" needs a name in lower case and a label");
        assert!(!OWN.contains(&name) && self.checks.iter().all(|c| c.name != name), "health: there are two checks named \"{name}\"");
        self.checks.push(Check { name: name.into(), label: label.into(), run: Arc::new(move || Box::pin(run())) });
        self
    }

    /// Turns off checks of the plugin: `database`, `queue`, `schedule`, `disk`, `storage`, `cache`,
    /// `migrations`, `debug`, `certificate` and `webhooks`.
    ///
    /// # Panics
    ///
    /// Panics when there is no check with that name.
    #[must_use]
    pub fn skip(mut self, names: &[&str]) -> Self {
        for name in names {
            assert!(OWN.contains(name), "health: there is no check \"{name}\" to skip");
            self.skipped.push((*name).to_owned());
        }
        self
    }

    /// What the detail of a check says to do about its problem. It is for the checks of the application,
    /// and also replaces the text of one of the plugin. Call it after [`Health::check`].
    ///
    /// # Panics
    ///
    /// Panics when there is no check with that name.
    #[must_use]
    pub fn help(mut self, name: &str, text: &str) -> Self {
        assert!(OWN.contains(&name) || self.checks.iter().any(|c| c.name == name), "health: there is no check \"{name}\" for a help");
        self.helps.retain(|(of, _)| of != name);
        self.helps.push((name.to_owned(), text.to_owned()));
        self
    }

    /// The language of the application.
    pub(crate) fn say<'a>(&self, english: &'a str, portuguese: &'a str) -> &'a str {
        if self.portuguese { portuguese } else { english }
    }

    fn title(&self) -> &'static str {
        if self.portuguese { "Saúde da aplicação" } else { "Application health" }
    }

    fn watches(&self, name: &str) -> bool {
        !self.skipped.iter().any(|s| s == name)
    }

    fn schedule_label(&self) -> String {
        self.say("Schedule", "Agendador").to_owned()
    }

    fn config(&self) -> Value {
        let seen = |field: &str, label: &str, kind: &str, more: Value| {
            let mut column = json!({"colsNomeFisico": field, "colsNomeLogico": label, "colsTipo": kind, "colsReadonly": true, "colsIsFilterable": true});
            if let (Some(column), Value::Object(more)) = (column.as_object_mut(), more) {
                column.extend(more);
            }
            column
        };
        let mut options = Map::new();
        options.insert("OK".into(), json!("ok"));
        options.insert(self.say("Problem", "Problema").into(), json!("problem"));
        let status = json!({"colsSelect": options, "colsRenderer": "badge", "colsRendererBadges": [{"value": "ok", "color": "green"}, {"value": "problem", "color": "red"}]});
        let moment = json!({"colsRenderer": "datetime"});
        json!({
            "displayName": self.title(), "displayNameSingular": self.say("Check", "Verificação"),
            "cols": [
                seen("label", self.say("Check", "Verificação"), "text", Value::Null),
                seen("status", "Status", "select", status),
                seen("message", self.say("Message", "Mensagem"), "text", Value::Null),
                seen("checked_at", self.say("Checked at", "Verificado em"), "datetime", moment.clone()),
                seen("changed_at", self.say("Since", "Desde"), "datetime", moment),
            ],
            "uiPreferences": {"defaultSort": "status", "defaultDirection": "DESC"},
            "permissions": {"showCreateButton": false, "showEditButton": false, "showDeleteButton": false, "showTrashButton": false},
        })
    }
}

static PLUGIN: OnceLock<Health> = OnceLock::new();

pub(crate) fn plugin() -> &'static Health {
    PLUGIN.get_or_init(Health::new)
}

impl Plugin for Health {
    fn name(&self) -> &str {
        "health"
    }

    fn register(&self, r: &mut PluginRegistry<'_>) {
        let mut plugin = self.clone();
        plugin.portuguese = r.locale() == "pt_BR";
        let screen =
            Screen::new("ptah-health", CHECKS).page("/ptah-health").label(plugin.title()).icon("bx bx-pulse").gate(Administrators).default_config(plugin.config()).panel(
                Panel::new(panel::show)
                    .action(plugin.say("Check now", "Verificar agora"), || async { store(&all().await).await })
                    .detail(detail::show)
                    .run_card(|name| async move { run_one(&name).await }),
            );
        let card = Widget::stat(plugin.say("Health: problems", "Saúde: problemas")).link("/ptah-health").cache(0).gate(Administrators).stat_from(problems);
        let _ = PLUGIN.set(plugin);

        let app = r.app();
        app.discover(env!("CARGO_CRATE_NAME"));
        app.migrations().add(health_migrations());
        app.schedule().command("ptah:health --scheduled").every_five_minutes();
        r.screen(screen);
        r.widget(card);
    }
}

/// Opens the screen to who manages the application, and looks at the schedule before it does: a
/// schedule that stopped cannot tell.
struct Administrators;

impl Gate for Administrators {
    fn allows<'a>(&'a self, request: &'a Request, action: Action) -> GateFuture<'a> {
        Box::pin(async move {
            if action != Action::Read || !ptah::can_manage_structure(request).await? {
                return Ok(false);
            }
            silent().await?;
            Ok(true)
        })
    }
}

/// The number of the card.
async fn problems() -> laravel::Result<(f64, Option<&'static str>)> {
    let n = db::table(CHECKS).filter(col("status").eq("problem")).count().await?;
    Ok((n as f64, Some(if n > 0 { "danger" } else { "success" })))
}

/// What a check found: a value for the card, which may be empty, and a text that explains it.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Answer {
    value: String,
    text: String,
}

/// The result of a check.
#[derive(Debug, Clone)]
struct Outcome {
    name: String,
    label: String,
    value: String,
    message: String,
    /// The technical error, for the screen.
    detail: String,
    problem: bool,
}

impl Outcome {
    fn status(&self) -> &'static str {
        if self.problem { "problem" } else { "ok" }
    }
}

/// What a check of the plugin finds: a problem in words for a person, or an unexpected error, which
/// goes to the log.
#[derive(Debug)]
pub(crate) enum Wrong {
    Problem(Answer),
    Error(laravel::Error),
}

impl<E: Into<laravel::Error>> From<E> for Wrong {
    fn from(error: E) -> Self {
        Self::Error(error.into())
    }
}

async fn look(name: &str, label: &str, run: impl Future<Output = Result<Answer, Wrong>>) -> Outcome {
    let plugin = plugin();
    let unknown = |text: &str| Answer { value: String::new(), text: text.to_owned() };
    let mut detail = String::new();
    let (found, problem) = match tokio::time::timeout(Duration::from_secs(10), run).await {
        Ok(Ok(found)) => (found, false),
        Ok(Err(Wrong::Problem(found))) => (found, true),
        Ok(Err(Wrong::Error(error))) => {
            tracing::warn!(check = name, %error, "ptah: a health check failed");
            detail = detail::first_line(&error.to_string());
            (unknown(plugin.say("It could not be checked. The log says why.", "Não foi possível verificar. O motivo está no log.")), true)
        }
        Err(_) => (unknown(plugin.say("It did not finish in 10 seconds.", "Não terminou em 10 segundos.")), true),
    };
    let text = if problem { detail::safe(&found.text) } else { found.text };
    let message: String = text.replace('\0', "").trim().chars().take(MESSAGE_SIZE).collect();
    Outcome { name: name.into(), label: label.into(), value: found.value, message, detail, problem }
}

/// Runs every check, in the order of the screen.
async fn all() -> Vec<Outcome> {
    let plugin = plugin();
    let mut out = Vec::new();
    for (name, label, _, run) in plugin.own() {
        if plugin.watches(name) {
            out.push(look(name, label, run).await);
        }
    }
    for check in &plugin.checks {
        out.push(look_at(check).await);
    }
    out
}

/// Runs a check of the application, whose error is the message.
async fn look_at(check: &Check) -> Outcome {
    let text = |text: String| Answer { value: String::new(), text };
    let run = async { (check.run)().await.map(text).map_err(|error| Wrong::Problem(text(error.to_string()))) };
    look(&check.name, &check.label, run).await
}

/// Runs a check from its detail.
async fn run_one(name: &str) -> laravel::Result<()> {
    let plugin = plugin();
    let own = plugin.own().into_iter().find(|(own, ..)| *own == name && plugin.watches(name));
    let result = if let Some((name, label, _, run)) = own {
        look(name, label, run).await
    } else if let Some(check) = plugin.checks.iter().find(|c| c.name == name) {
        look_at(check).await
    } else {
        return Ok(());
    };
    let stored = db::table(CHECKS).filter(col("name").eq(name.to_owned())).get::<JsonRow>().await?;
    keep(&result, &stored, laravel::now().timestamp()).await?;
    panel::remember(&[result]).await
}

fn at(time: Timestamp) -> db::Value<'static> {
    db::Value::Timestamp(Some(time))
}

/// The instant `minutes` ago.
pub(crate) fn ago(minutes: i64) -> laravel::Result<db::Value<'static>> {
    Ok(at(laravel::now().checked_sub(minutes.minutes())?.timestamp()))
}

/// Marks a schedule that stopped, or that never ran.
async fn silent() -> laravel::Result<()> {
    let plugin = plugin();
    if !plugin.watches("schedule") {
        return Ok(());
    }
    let now = laravel::now().timestamp();
    let line = || db::table(CHECKS).filter(col("name").eq("schedule"));
    if line().count().await? == 0 {
        let message = plugin.say("It has not run yet: put schedule:run in the cron of the server.", "Ainda não rodou: coloque o schedule:run no cron do servidor.");
        let values = Values::new()
            .set("name", "schedule")
            .set("label", plugin.schedule_label())
            .set("status", "problem")
            .set("message", message.to_owned())
            .set("changed_at", at(now));
        db::table(CHECKS).insert_or_ignore(values).await?;
        return Ok(());
    }
    let message = plugin.say("It has not run for more than 10 minutes.", "Não roda há mais de 10 minutos.").to_owned();
    let changed = line()
        .filter(col("status").eq("ok") & col("checked_at").lt(ago(LATE)?))
        .update(Values::new().set("status", "problem").set("message", message.clone()).set("changed_at", at(now)))
        .await?;
    if changed > 0 {
        let stopped = Outcome { name: "schedule".into(), label: plugin.schedule_label(), value: String::new(), message, detail: String::new(), problem: true };
        tell(&stopped).await;
        detail::note(&stopped, now).await?;
    }
    Ok(())
}

/// Keeps the last result of each check, and tells the MASTERs about the ones that changed.
async fn store(results: &[Outcome]) -> laravel::Result<()> {
    let now = laravel::now().timestamp();
    let stored = db::table(CHECKS).get::<JsonRow>().await?;
    for r in results {
        keep(r, &stored, now).await?;
    }
    panel::remember(results).await?;
    // The checks that are gone.
    for JsonRow(line) in &stored {
        let name = text(line, "name");
        if !(results.iter().any(|r| r.name == name) || name == "schedule" && plugin().watches("schedule")) {
            for table in [CHECKS, EVENTS] {
                db::table(table).filter(col("name").eq(name.clone())).delete().await?;
            }
        }
    }
    detail::forget().await
}

fn text(row: &Map<String, Value>, field: &str) -> String {
    row.get(field).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// Stores the result of a check.
async fn keep(r: &Outcome, stored: &[JsonRow], now: Timestamp) -> laravel::Result<()> {
    let Some(JsonRow(line)) = stored.iter().find(|JsonRow(line)| text(line, "name") == r.name) else {
        let values = Values::new()
            .set("name", r.name.clone())
            .set("label", r.label.clone())
            .set("status", r.status())
            .set("value", r.value.clone())
            .set("message", r.message.clone())
            .set("checked_at", at(now))
            .set("changed_at", at(now));
        if db::table(CHECKS).insert_or_ignore(values).await? > 0 && r.problem {
            tell(r).await;
        }
        return detail::note(r, now).await;
    };
    // Of two runs at the same time, only one sees the status change.
    let changed = db::table(CHECKS)
        .filter(col("name").eq(r.name.clone()) & col("status").ne(r.status()))
        .update(Values::new().set("status", r.status()).set("changed_at", at(now)))
        .await?;
    db::table(CHECKS)
        .filter(col("name").eq(r.name.clone()))
        .update(Values::new().set("label", r.label.clone()).set("value", r.value.clone()).set("message", r.message.clone()).set("checked_at", at(now)))
        .await?;
    // The first run of the schedule is not news.
    if changed > 0 && (r.problem || line.get("checked_at").is_some_and(|v| !v.is_null())) {
        tell(r).await;
    }
    detail::note(r, now).await
}

async fn tell(r: &Outcome) {
    let plugin = plugin();
    let (title, kind) = if r.problem { (plugin.say(": there is a problem", ": há um problema"), "danger") } else { (plugin.say(": back to normal", ": voltou ao normal"), "success") };
    let notice = Notification::new(format!("{}{title}", r.label))
        .kind(kind)
        .category("health")
        .icon("bx bx-pulse")
        .url("/ptah-health")
        .body(r.message.clone())
        .action_label(plugin.say("See the health", "Ver a saúde"));
    if let Err(error) = ptah::notify_masters(notice).await {
        tracing::warn!(check = r.name, %error, "ptah: nobody was told about a health check");
    }
}

/// What the table says of the schedule.
async fn alive_now() -> laravel::Result<Option<Outcome>> {
    silent().await?;
    let line = db::table(CHECKS).filter(col("name").eq("schedule")).first::<JsonRow>().await?;
    Ok(line.map(|JsonRow(line)| {
        let text = |field: &str| line.get(field).and_then(Value::as_str).unwrap_or_default().to_owned();
        Outcome { name: "schedule".into(), label: plugin().schedule_label(), value: String::new(), message: text("message"), detail: String::new(), problem: text("status") != "ok" }
    }))
}

/// Check the application, and exit with an error when there is a problem.
#[command("ptah:health")]
pub async fn health(
    /// Run as the schedule does: note that it is alive, and do not exit with an error.
    #[arg(long)]
    scheduled: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let plugin = plugin();
    let mut results = all().await;
    if scheduled && plugin.watches("schedule") {
        results.push(Outcome { name: "schedule".into(), label: plugin.schedule_label(), value: String::new(), message: plugin.say("Running.", "Rodando.").into(), detail: String::new(), problem: false });
    }
    let mut stored = store(&results).await;
    if stored.is_ok() && !scheduled && plugin.watches("schedule") {
        match alive_now().await {
            Ok(alive) => results.extend(alive),
            Err(error) => stored = Err(error),
        }
    }
    for r in &results {
        let line = format!("{}: {}", r.label, r.message);
        if r.problem { console.error(line) } else { console.success(line) }
    }
    if let Err(error) = stored {
        tracing::error!(%error, "ptah: the results of the health checks were not stored");
        console.error("The results were not stored.");
        return Ok(1);
    }
    Ok(u8::from(!scheduled && results.iter().any(|r| r.problem)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn answers() {
        let well = look("x", "X", async { Ok(Answer { value: "1".into(), text: " fine ".into() }) }).await;
        assert_eq!((well.message.as_str(), well.status()), ("fine", "ok"));
        let wrong = look("x", "X", async { Err(Wrong::Problem(Answer { value: String::new(), text: "a".repeat(600) })) }).await;
        assert_eq!((wrong.message.len(), wrong.status()), (500, "problem"));
        // What is unexpected goes to the log, not to the screen.
        let hidden = look("x", "X", async { Err(laravel::Error::msg("password=secret").into()) }).await;
        assert!(hidden.problem && !hidden.message.contains("secret"));
        assert_eq!(hidden.detail, "password=***");
        let own = look("x", "X", async { Err(Wrong::Problem(Answer { value: String::new(), text: "token: abc refused".into() })) }).await;
        assert_eq!((own.message.as_str(), own.detail.as_str()), ("token: *** refused", ""));
    }

    #[test]
    #[should_panic(expected = "there is no check \"erp\" for a help")]
    fn a_help_without_a_check() {
        let _ = Health::new().help("erp", "Call.");
    }

    #[test]
    #[should_panic(expected = "there is no check \"disc\" to skip")]
    fn a_check_that_does_not_exist() {
        let _ = Health::new().skip(&["disc"]);
    }

    #[test]
    #[should_panic(expected = "there are two checks named \"queue\"")]
    fn a_name_in_use() {
        let _ = Health::new().check("queue", "Queue", || async { Ok(String::new()) });
    }

    #[test]
    #[should_panic(expected = "needs a name in lower case")]
    fn a_wrong_name() {
        let _ = Health::new().check("My ERP", "ERP", || async { Ok(String::new()) });
    }
}
