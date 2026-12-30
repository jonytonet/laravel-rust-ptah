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
type CallOf<T> = Arc<dyn Fn(String) -> Later<T> + Send + Sync>;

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
    detail: Option<CallOf<Option<PanelDetail>>>,
    run_card: Option<CallOf<()>>,
    refresh: Option<Duration>,
}

impl Panel {
    /// `show` returns the panel as it is now. An open page asks again every minute.
    pub fn new<F>(show: impl Fn() -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = laravel::Result<PanelView>> + Send + 'static,
    {
        Self { show: Arc::new(move || Box::pin(show())), action: None, detail: None, run_card: None, refresh: Some(Duration::from_secs(60)) }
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

    /// What a click on a card opens, by the key of the card, or `None` when there is no such card.
    /// Without it the cards do not open.
    #[must_use]
    pub fn detail<F>(mut self, detail: impl Fn(String) -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = laravel::Result<Option<PanelDetail>>> + Send + 'static,
    {
        self.detail = Some(Arc::new(move |card| Box::pin(detail(card))));
        self
    }

    /// Runs one card, for the ones whose detail says `runs`. It goes on when the person leaves the page.
    #[must_use]
    pub fn run_card<F>(mut self, run: impl Fn(String) -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.run_card = Some(Arc::new(move |card| Box::pin(run(card))));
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
        let cards: Vec<Value> = view.cards.iter().map(PanelCard::payload).collect();
        json!({"data": {
            "title": view.title, "tone": view.tone.key(), "checked_at": instant(view.checked_at),
            "poll_ms": self.refresh.map(|every| u64::try_from(every.as_millis()).unwrap_or(u64::MAX)),
            "action": self.action.as_ref().map(|(label, _)| label), "details": self.detail.is_some(), "cards": cards,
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

impl PanelCard {
    fn payload(&self) -> Value {
        let marks: Vec<Value> = self.history.iter().map(|m| json!({"from": instant(Some(m.from)), "to": instant(Some(m.to)), "tone": m.tone.key(), "text": m.text})).collect();
        json!({
            "key": self.key, "label": self.label, "tone": self.tone.key(), "icon": self.icon, "value": self.value, "text": self.text,
            "since": instant(self.since), "history": marks,
        })
    }
}

/// What a click on a card opens.
#[derive(Debug, Clone, Default)]
pub struct PanelDetail {
    pub card: PanelCard,
    /// What to do.
    pub help: String,
    pub lists: Vec<PanelList>,
    /// The times it had a problem in the last `days`, from the newest.
    pub events: Vec<PanelEvent>,
    pub days: u32,
    /// Offers a button that calls [`Panel::run_card`].
    pub runs: bool,
}

/// A list of a detail, such as the jobs that failed.
#[derive(Debug, Clone, Default)]
pub struct PanelList {
    pub title: String,
    pub items: Vec<PanelItem>,
}

/// A line of a list. `detail` is technical, such as an error.
#[derive(Debug, Clone, Default)]
pub struct PanelItem {
    pub title: String,
    pub detail: String,
    pub at: Option<Timestamp>,
}

/// A time with a problem. `to` is `None` while it goes on.
#[derive(Debug, Clone)]
pub struct PanelEvent {
    pub from: Timestamp,
    pub to: Option<Timestamp>,
    pub text: String,
    pub detail: String,
}

impl PanelDetail {
    fn payload(&self, runs: bool) -> Value {
        let item = |i: &PanelItem| json!({"title": i.title, "detail": i.detail, "at": instant(i.at)});
        let lists: Vec<Value> = self.lists.iter().map(|l| json!({"title": l.title, "items": l.items.iter().map(item).collect::<Vec<_>>()})).collect();
        let events: Vec<Value> = self.events.iter().map(|e| json!({"from": instant(Some(e.from)), "to": instant(e.to), "text": e.text, "detail": e.detail})).collect();
        json!({"data": {"card": self.card.payload(), "help": self.help, "lists": lists, "events": events, "days": self.days, "runs": runs && self.runs}})
    }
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

/// The detail of the card of the address.
async fn card_of(panel: &Panel, card: &str) -> laravel::Result<PanelDetail> {
    let Some(detail) = &panel.detail else { laravel::abort!(404) };
    let Some(found) = detail(card.to_owned()).await? else { laravel::abort!(404) };
    Ok(found)
}

pub async fn show_card(Params((key, card)): Params<(String, String)>, request: Request) -> laravel::Result<Json<Value>> {
    let panel = panel_of(&key, &request).await?;
    Ok(Json(card_of(&panel, &card).await?.payload(panel.run_card.is_some())))
}

pub async fn run_card(Params((key, card)): Params<(String, String)>, request: Request) -> laravel::Result<Json<Value>> {
    let panel = panel_of(&key, &request).await?;
    let Some(run) = &panel.run_card else { laravel::abort!(404) };
    if !card_of(&panel, &card).await?.runs {
        laravel::abort!(404)
    }
    run(card.clone()).await?;
    Ok(Json(card_of(&panel, &card).await?.payload(true)))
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
        assert_eq!(quiet["data"]["details"], json!(false));
        assert_eq!(Panel::new(|| async { Ok(PanelView::default()) }).detail(|_| async { Ok(None) }).payload(&PanelView::default())["data"]["details"], json!(true));
    }

    #[test]
    fn detail() {
        let at: Timestamp = "2026-12-29T12:00:00.5Z".parse().unwrap();
        let detail = PanelDetail {
            lists: vec![PanelList { title: "Jobs".into(), items: vec![PanelItem { title: "x".into(), at: Some(at), ..Default::default() }] }],
            events: vec![PanelEvent { from: at, to: None, text: "down".into(), detail: String::new() }],
            days: 30,
            runs: true,
            ..Default::default()
        };
        let data = &detail.payload(true)["data"];
        assert_eq!((&data["lists"][0]["items"][0]["at"], &data["events"][0]["to"], &data["runs"]), (&json!("2026-12-29T12:00:00Z"), &Value::Null, &json!(true)));
        assert_eq!(detail.payload(false)["data"]["runs"], json!(false));
    }
}
