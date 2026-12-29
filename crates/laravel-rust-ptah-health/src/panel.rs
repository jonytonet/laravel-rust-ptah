//! The screen: a card for each check, with its last 24 hours. The history of a check is a line for each
//! half hour: how many times it ran, and how many found a problem.

use laravel::db::{self, Values, col};
use laravel::time::Timestamp;
use ptah::{JsonRow, PanelCard, PanelMark, PanelView, Tone};
use serde_json::{Map, Value};

use crate::{CHECKS, HISTORY, Health, Outcome, at, plugin};

/// The seconds of a line of the history.
const PERIOD: i64 = 30 * 60;
/// 24 hours, and the half hour that is going on.
const MARKS: i64 = 49;

fn started(now: Timestamp) -> i64 {
    now.as_second().div_euclid(PERIOD) * PERIOD
}

fn second(at: i64) -> laravel::Result<Timestamp> {
    Ok(Timestamp::from_second(at)?)
}

/// Adds a run to the history, and drops what the screen no longer shows.
pub(crate) async fn remember(results: &[Outcome]) -> laravel::Result<()> {
    let started = started(laravel::now().timestamp());
    for r in results {
        let line = || Ok::<_, laravel::Error>(db::table(HISTORY).filter(col("name").eq(r.name.clone()) & col("started_at").eq(at(second(started)?))));
        db::table(HISTORY).insert_or_ignore(Values::new().set("name", r.name.clone()).set("started_at", at(second(started)?))).await?;
        line()?.increment("runs", 1).await?;
        if r.problem {
            line()?.increment("problems", 1).await?;
        }
    }
    db::table(HISTORY).filter(col("started_at").lt(at(second(started - MARKS * PERIOD)?))).delete().await?;
    Ok(())
}

fn text(row: &Map<String, Value>, field: &str) -> String {
    row.get(field).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn number(row: &Map<String, Value>, field: &str) -> i64 {
    row.get(field).and_then(Value::as_i64).unwrap_or_default()
}

/// An instant of the database, which is in UTC and may not say so.
fn moment(row: &Map<String, Value>, field: &str) -> Option<Timestamp> {
    let text = row.get(field)?.as_str()?;
    if text.ends_with('Z') || text.contains('+') { text.parse().ok() } else { format!("{text}Z").parse().ok() }
}

impl Health {
    /// The bars of a check.
    fn history(&self, name: &str, lines: &[JsonRow], now: Timestamp) -> laravel::Result<Vec<PanelMark>> {
        (0..MARKS)
            .map(|i| {
                let from = started(now) + (i - MARKS + 1) * PERIOD;
                let line = lines.iter().find(|JsonRow(line)| text(line, "name") == name && moment(line, "started_at").is_some_and(|at| at.as_second() == from));
                let (tone, text) = line.map_or((Tone::None, String::new()), |JsonRow(line)| self.period(number(line, "runs"), number(line, "problems")));
                Ok(PanelMark { from: second(from)?, to: second(from + PERIOD)?, tone, text })
            })
            .collect()
    }

    /// What happened in half an hour.
    fn period(&self, runs: i64, problems: i64) -> (Tone, String) {
        let checks = match runs {
            ..=0 => return (Tone::None, String::new()),
            1 => self.say("1 check", "1 verificação").to_owned(),
            _ => format!("{runs} {}", self.say("checks", "verificações")),
        };
        if problems == 0 {
            return (Tone::Success, checks);
        }
        let tone = if problems < runs { Tone::Warn } else { Tone::Danger };
        (tone, format!("{checks}, {problems} {}", self.say("with a problem", "com problema")))
    }

    fn conclusion(&self, wrong: usize, checked: bool) -> (String, Tone) {
        match wrong {
            0 if !checked => (self.say("Nothing was checked yet", "Nada foi verificado ainda").to_owned(), Tone::Primary),
            0 => (self.say("Everything is working", "Tudo funcionando").to_owned(), Tone::Success),
            1 => (self.say("1 problem", "1 problema").to_owned(), Tone::Danger),
            _ => (format!("{wrong} {}", self.say("problems", "problemas")), Tone::Danger),
        }
    }

    /// The names of the checks and their icons, in the order of the screen.
    fn known(&self) -> Vec<(String, &'static str)> {
        let own = self.own().into_iter().map(|(name, _, icon, _)| (name.to_owned(), icon));
        own.chain(self.checks.iter().map(|c| (c.name.clone(), "bx bx-plug"))).chain([("schedule".to_owned(), "bx bx-time-five")]).collect()
    }
}

pub(crate) async fn show() -> laravel::Result<PanelView> {
    let plugin = plugin();
    let now = laravel::now().timestamp();
    let found = db::table(CHECKS).order_by(col("id").asc()).get::<JsonRow>().await?;
    let lines = db::table(HISTORY).filter(col("started_at").gt(at(second(started(now) - MARKS * PERIOD)?))).get::<JsonRow>().await?;

    let (mut view, mut wrong) = (PanelView::default(), 0);
    for (name, icon) in plugin.known() {
        // A check that is gone stays in the table until the next run.
        let Some(JsonRow(line)) = found.iter().find(|JsonRow(line)| text(line, "name") == name) else { continue };
        let well = text(line, "status") == "ok";
        wrong += usize::from(!well);
        let value = Some(text(line, "value")).filter(|value| !value.is_empty());
        view.checked_at = view.checked_at.max(moment(line, "checked_at"));
        view.cards.push(PanelCard {
            label: text(line, "label"),
            tone: if well { Tone::Success } else { Tone::Danger },
            icon: icon.to_owned(),
            value: value.unwrap_or_else(|| if well { "OK" } else { plugin.say("Problem", "Problema") }.to_owned()),
            text: text(line, "message"),
            since: moment(line, "changed_at"),
            history: plugin.history(&name, &lines, now)?,
            key: name,
        });
    }
    (view.title, view.tone) = plugin.conclusion(wrong, view.checked_at.is_some());
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bars() {
        let p = Health::new();
        let now: Timestamp = "2026-12-29T12:40:00Z".parse().unwrap();
        let row = |name: &str, at: &str, runs: i64, problems: i64| {
            let line = json!({"name": name, "started_at": at, "runs": runs, "problems": problems});
            JsonRow(line.as_object().unwrap().clone())
        };
        let lines = [row("x", "2026-12-29T12:30:00", 1, 0), row("x", "2026-12-28T12:30:00Z", 6, 2), row("y", "2026-12-29T12:00:00Z", 6, 6)];
        let bars = p.history("x", &lines, now).unwrap();
        assert_eq!((bars.len(), bars[0].tone, bars[0].text.as_str()), (49, Tone::Warn, "6 checks, 2 with a problem"));
        assert_eq!((bars[48].tone, bars[48].text.as_str(), bars[47].tone), (Tone::Success, "1 check", Tone::None));
        assert!(bars[48].from <= now && now < bars[48].to);
        assert_eq!(p.period(6, 6), (Tone::Danger, "6 checks, 6 with a problem".into()));
    }

    #[test]
    fn conclusions() {
        let p = Health::new();
        assert_eq!(p.conclusion(0, true), ("Everything is working".into(), Tone::Success));
        assert_eq!(p.conclusion(0, false).1, Tone::Primary);
        assert_eq!((p.conclusion(1, true).0, p.conclusion(2, true).0), ("1 problem".into(), "2 problems".into()));
    }
}
