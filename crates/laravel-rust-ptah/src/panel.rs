//! A panel: what a screen shows in place of its listing, with cards of what is going on now, such as
//! the health of the application. The `PtahPanel` of @ptah-ui/kit draws it.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use laravel::prelude::*;
use laravel::time::Timestamp;
use serde_json::{Value, json};

use crate::gate::{self, Action};
use crate::screens::{self, Screen};

type Later<T> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send>>;
type Call<T> = Arc<dyn Fn() -> Later<T> + Send + Sync>;

/// The panel of a screen ([`Screen::panel`]). Whoever reads the screen sees it.
///
/// ```ignore
/// Panel::new(|| async { Ok(PanelView { title: "All is well".into(), ..Default::default() }) })
///     .action("Check now", || async { check().await })
/// ```
#[derive(Clone)]
pub struct Panel {
    show: Call<PanelView>,
    action: Option<(String, Call<()>)>,
    refresh: Option<Duration>,
}

impl Panel {
    /// `show` returns the panel as it is now. An open page asks again every minute.
    pub fn new<F>(show: impl Fn() -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = laravel::Result<PanelView>> + Send + 'static,
    {
        Self { show: Arc::new(move || Box::pin(show())), action: None, refresh: Some(Duration::from_secs(60)) }
    }

    /// A button that calls `run` and shows the panel again. Whoever reads the screen may use it, and
    /// it goes on when the person leaves the page.
    #[must_use]
    pub fn action<F>(mut self, label: &str, run: impl Fn() -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.action = Some((label.to_owned(), Arc::new(move || Box::pin(run()))));
        self
    }

    /// How often an open page asks again. `None`: never.
    #[must_use]
    pub fn refresh(mut self, every: Option<Duration>) -> Self {
        self.refresh = every;
        self
    }

    /// The panel as the kit reads it.
    fn payload(&self, view: &PanelView) -> Value {
        let cards: Vec<Value> = view
            .cards
            .iter()
            .map(|c| {
                let marks: Vec<Value> = c.history.iter().map(|m| json!({"from": instant(Some(m.from)), "to": instant(Some(m.to)), "tone": m.tone.key(), "text": m.text})).collect();
                json!({
                    "key": c.key, "label": c.label, "tone": c.tone.key(), "icon": c.icon, "value": c.value, "text": c.text,
                    "since": instant(c.since), "history": marks,
                })
            })
            .collect();
        json!({"data": {
            "title": view.title, "tone": view.tone.key(), "checked_at": instant(view.checked_at),
            "poll_ms": self.refresh.map(|every| u64::try_from(every.as_millis()).unwrap_or(u64::MAX)),
            "action": self.action.as_ref().map(|(label, _)| label), "cards": cards,
        }})
    }
}

impl std::fmt::Debug for Panel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Panel").field("refresh", &self.refresh).finish_non_exhaustive()
    }
}

/// The color of a panel, of a card, or of a mark.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Success,
    Warn,
    Danger,
    Primary,
    /// A mark without an answer.
    None,
}

impl Tone {
    fn key(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Warn => "warn",
            Self::Danger => "danger",
            Self::Primary => "primary",
            Self::None => "none",
        }
    }
}

/// A panel at a moment.
#[derive(Debug, Clone, Default)]
pub struct PanelView {
    /// The conclusion, such as "2 problems", and its color.
    pub title: String,
    pub tone: Tone,
    /// When somebody looked. `None`: never.
    pub checked_at: Option<Timestamp>,
    pub cards: Vec<PanelCard>,
}

/// A card. The ones in the tones `Danger` and `Warn` come first, and larger.
#[derive(Debug, Clone, Default)]
pub struct PanelCard {
    /// Unique in the panel.
    pub key: String,
    pub label: String,
    pub tone: Tone,
    /// A class of Boxicons, such as `bx bx-hdd`.
    pub icon: String,
    /// What matters, large: "12 GB". `text` explains it.
    pub value: String,
    pub text: String,
    /// When it got this tone.
    pub since: Option<Timestamp>,
    /// Drawn as bars, from the oldest.
    pub history: Vec<PanelMark>,
}

/// A period of the history of a card.
#[derive(Debug, Clone)]
pub struct PanelMark {
    pub from: Timestamp,
    pub to: Timestamp,
    pub tone: Tone,
    pub text: String,
}

/// An instant without the fraction of a second.
fn instant(at: Option<Timestamp>) -> Option<String> {
    Some(Timestamp::from_second(at?.as_second()).ok()?.to_string())
}

/// The panel of the address, for who may read its screen.
async fn panel_of(key: &str, request: &Request) -> laravel::Result<Panel> {
    let Some((screen, panel)) = screens::find(key).and_then(|screen: Screen| Some((screen.clone(), screen.panel?))) else { laravel::abort!(404) };
    gate::authorize(&screen, request, Action::Read).await?;
    Ok(panel)
}

pub async fn show(Params(key): Params<String>, request: Request) -> laravel::Result<Json<Value>> {
    let panel = panel_of(&key, &request).await?;
    Ok(Json(panel.payload(&(panel.show)().await?)))
}

pub async fn run(Params(key): Params<String>, request: Request) -> laravel::Result<Json<Value>> {
    let panel = panel_of(&key, &request).await?;
    let Some((_, action)) = &panel.action else { laravel::abort!(404) };
    action().await?;
    Ok(Json(panel.payload(&(panel.show)().await?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload() {
        let panel = Panel::new(|| async { Ok(PanelView::default()) });
        let at: Timestamp = "2026-12-29T12:00:00.5Z".parse().unwrap();
        let view = PanelView {
            title: "1 problem".into(),
            tone: Tone::Danger,
            checked_at: Some(at),
            cards: vec![PanelCard { key: "x".into(), history: vec![PanelMark { from: at, to: at, tone: Tone::None, text: String::new() }], ..Default::default() }],
        };
        let data = &panel.payload(&view)["data"];
        assert_eq!((&data["tone"], &data["checked_at"], &data["poll_ms"], &data["action"]), (&json!("danger"), &json!("2026-12-29T12:00:00Z"), &json!(60000), &Value::Null));
        assert_eq!((&data["cards"][0]["since"], &data["cards"][0]["history"][0]["tone"]), (&Value::Null, &json!("none")));
        let quiet = panel.refresh(None).action("Go", || async { Ok(()) }).payload(&PanelView::default());
        assert_eq!((&quiet["data"]["poll_ms"], &quiet["data"]["action"], &quiet["data"]["cards"]), (&Value::Null, &json!("Go"), &json!([])));
    }
}
