//! App state and the per-frame `poll` that brings background results in.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use rune::{Latest, TextEdit, Tx};
use tt_core::pages::model_card::{model_card, ModelCard};
use tt_core::pages::models::{models_page, ModelRow, ModelsPage};
use tt_core::pages::overview::{overview_page, OverviewPage, Range};

use crate::service::{Shared, Status};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Overview,
    Models,
    Compare,
    Families,
    Trends,
    Projects,
    Activity,
    WackCode,
    WackChatter,
}

impl Page {
    pub const ALL: [Page; 9] = [
        Page::Overview,
        Page::Models,
        Page::Compare,
        Page::Families,
        Page::Trends,
        Page::Projects,
        Page::Activity,
        Page::WackCode,
        Page::WackChatter,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Page::Overview => "overview",
            Page::Models => "models",
            Page::Compare => "compare",
            Page::Families => "families",
            Page::Trends => "trends",
            Page::Projects => "projects",
            Page::Activity => "activity",
            Page::WackCode => "wackcode",
            Page::WackChatter => "wackchatter",
        }
    }
}

/// What the Models page ranks and measures by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Measure {
    #[default]
    Tokens,
    Cost,
    Calls,
}

impl Measure {
    pub const ALL: [Measure; 3] = [Measure::Tokens, Measure::Cost, Measure::Calls];

    pub fn label(self) -> &'static str {
        match self {
            Measure::Tokens => "tokens",
            Measure::Cost => "cost",
            Measure::Calls => "calls",
        }
    }
}

/// How a card's project list is ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProjectSort {
    #[default]
    Tokens,
    Recent,
}

/// The ranges the Models page and its cards offer (no year view, as designed).
pub const MODEL_RANGES: [Range; 4] = [Range::D7, Range::D30, Range::D90, Range::All];

/// The open model card's own view state. Its data lives in `ModelsUi::snap`.
#[derive(Debug, Clone, PartialEq)]
pub struct CardUi {
    pub model: String,
    pub range: Range,
    pub running_total: bool,
    pub rolling: bool,
    /// The day under the pointer on the card's chart.
    pub hover: Option<usize>,
    pub sort: ProjectSort,
}

/// The last card snapshot that landed, and which model and range it is for.
/// Kept apart from `CardUi` so a card closed and opened again shows at once.
#[derive(Debug, Clone, PartialEq)]
pub struct CardSnap {
    pub model: String,
    pub range: Range,
    /// `None` when the model has no visible usage.
    pub card: Option<Arc<ModelCard>>,
}

type CardResult = (String, Range, Result<Option<ModelCard>, String>);

/// The Models page and its cards.
pub struct ModelsUi {
    pub range: Range,
    pub measure: Measure,
    pub search: TextEdit,
    /// Leaderboard group lines that are open, by `FeedItem::key`.
    pub open: HashSet<String>,
    pub page: Option<Arc<ModelsPage>>,
    pub error: Option<String>,
    pub card: Option<CardUi>,
    pub snap: Option<CardSnap>,
    pub project_search: TextEdit,
    /// Where the list is scrolled to, written by its viewport as it moves, so
    /// coming back from a card puts it where it was.
    pub list_offset: Rc<Cell<f32>>,
    /// The figures counting to a new measure, if one was just picked.
    pub count: Option<Count>,
    /// The top-6 bar under the pointer, which shows its exact figure.
    pub share_hover: Option<String>,
    query: Latest<Result<ModelsPage, String>>,
    card_query: Latest<CardResult>,
}

/// How long a measure switch counts for (TT1's top-6 figures took 1.1 s).
pub const COUNT_SECS: f64 = 1.1;

/// TT1's count: when the measure switches, each figure runs from what it
/// showed to its new value on an ease-out, in the new measure's format, so
/// tokens falling to dollars sweep down through the billions. `poll` drives
/// it a frame at a time and drops it when it lands.
#[derive(Debug, Clone, PartialEq)]
pub struct Count {
    /// When it began on the window's clock; `poll` sets it on its first frame.
    pub start: Option<f64>,
    /// Each model's figure as it read when the switch came.
    pub from: HashMap<String, f64>,
    /// How far along, eased, 0..=1.
    pub progress: f64,
}

impl Default for ModelsUi {
    fn default() -> Self {
        ModelsUi {
            range: Range::All,
            measure: Measure::Tokens,
            search: TextEdit::default(),
            open: HashSet::new(),
            page: None,
            error: None,
            card: None,
            snap: None,
            project_search: TextEdit::default(),
            list_offset: Rc::new(Cell::new(0.0)),
            count: None,
            share_hover: None,
            query: Latest::default(),
            card_query: Latest::default(),
        }
    }
}

impl ModelsUi {
    /// Switch the measure, counting every figure from what it shows now.
    pub fn set_measure(&mut self, m: Measure) {
        if m == self.measure {
            return;
        }
        let from = self.page.as_ref().map(|p| p.rows.iter().map(|r| (r.model.clone(), self.shown(r))).collect());
        self.measure = m;
        self.count = from.map(|from| Count { start: None, from, progress: 0.0 });
    }

    /// A model's figure under the measure as it reads right now: part way
    /// from its old figure while a switch counts, its value otherwise.
    pub fn shown(&self, r: &ModelRow) -> f64 {
        let to = crate::pages::models::value(r, self.measure);
        match self.count.as_ref().and_then(|c| c.from.get(&r.model)) {
            Some(&from) => from + (to - from) * self.count.as_ref().map_or(1.0, |c| c.progress),
            None => to,
        }
    }

    /// The open card's snapshot, if one has landed for its model. A range
    /// switch keeps the previous range's numbers up until the new ones land.
    pub fn card_page(&self) -> Option<&ModelCard> {
        let (ui, snap) = (self.card.as_ref()?, self.snap.as_ref()?);
        if snap.model == ui.model { snap.card.as_deref() } else { None }
    }

    /// Whether the open card's model turned out to have no visible usage.
    pub fn card_missing(&self) -> bool {
        match (self.card.as_ref(), self.snap.as_ref()) {
            (Some(ui), Some(snap)) => snap.model == ui.model && snap.range == ui.range && snap.card.is_none(),
            _ => false,
        }
    }
}

/// The key of the page's scroll viewport: each view keeps its own position.
pub fn scroll_key(s: &State) -> String {
    match (s.page, s.models.card.as_ref()) {
        (Page::Models, Some(card)) => format!("page/models/card/{}", card.model),
        (page, _) => format!("page/{}", page.label()),
    }
}

pub struct State {
    pub shared: Arc<Shared>,
    pub page: Page,
    pub range: Range,
    /// The last snapshot that landed. It stays on screen while a newer one is
    /// worked out, so a refresh never blanks or reloads anything.
    pub overview: Option<Arc<OverviewPage>>,
    /// The day under the pointer on the overview chart.
    pub hover: Option<usize>,
    pub synced_at: i64,
    pub status: Status,
    pub error: Option<String>,
    pub models: ModelsUi,
    overview_query: Latest<Result<OverviewPage, String>>,
}

impl State {
    pub fn new(shared: Arc<Shared>) -> Self {
        State {
            shared,
            page: Page::Overview,
            range: Range::All,
            overview: None,
            hover: None,
            synced_at: 0,
            status: Status::Opening,
            error: None,
            models: ModelsUi::default(),
            overview_query: Latest::default(),
        }
    }

    pub fn set_waker(&mut self, waker: rune::Waker) {
        self.overview_query.set_waker(waker.clone());
        self.models.query.set_waker(waker.clone());
        self.models.card_query.set_waker(waker.clone());
        self.shared.set_waker(waker);
    }

    pub fn set_range(&mut self, range: Range) {
        if self.range != range {
            self.range = range;
            self.hover = None;
        }
    }

    /// Show `page`. Picking Models while a card is open goes back to the list.
    pub fn go(&mut self, page: Page, tx: &mut Tx) {
        if page == Page::Models && self.page == Page::Models && self.models.card.is_some() {
            self.close_card(tx);
        }
        self.page = page;
    }

    /// Open `model`'s card at the list's range, from anywhere in the app.
    pub fn open_card(&mut self, model: String) {
        let range = self.models.range;
        self.page = Page::Models;
        self.models.project_search = TextEdit::default();
        self.models.card = Some(CardUi {
            model,
            range,
            running_total: false,
            rolling: false,
            hover: None,
            sort: ProjectSort::Tokens,
        });
    }

    /// Back to the list, as it was left: scrolled to the same place, with its
    /// measure, search and open leaderboard lines untouched.
    pub fn close_card(&mut self, tx: &mut Tx) {
        if self.models.card.take().is_some() {
            tx.scroll_to_instant("page/models", 0.0, self.models.list_offset.get());
        }
    }
}

/// Take in a Models snapshot. As `land`: an identical one changes nothing.
pub fn land_models(s: &mut State, result: Result<ModelsPage, String>) -> bool {
    let m = &mut s.models;
    match result {
        Ok(page) => {
            if m.page.as_deref() == Some(&page) {
                return false;
            }
            m.page = Some(Arc::new(page));
            m.error = None;
            true
        }
        Err(e) => {
            if m.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            m.error = Some(e);
            true
        }
    }
}

/// Take in a card snapshot. One for a card that has since closed is kept (it
/// shows at once if that card opens again); an identical one changes nothing;
/// hover survives unless its day is gone.
pub fn land_card(s: &mut State, (model, range, result): CardResult) -> bool {
    let m = &mut s.models;
    let card = match result {
        Ok(card) => card,
        Err(e) => {
            if m.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            m.error = Some(e);
            return true;
        }
    };
    if let Some(snap) = &m.snap
        && snap.model == model
        && snap.range == range
        && snap.card.as_deref() == card.as_ref()
    {
        return false;
    }
    if let (Some(ui), Some(c)) = (m.card.as_mut(), card.as_ref())
        && (ui.hover.is_some_and(|h| h >= c.columns().len()) || ui.range != range)
    {
        ui.hover = None;
    }
    // Only a snapshot for the open card changes what is on screen.
    let shown = m.card.as_ref().is_some_and(|ui| ui.model == model);
    m.snap = Some(CardSnap { model, range, card: card.map(Arc::new) });
    m.error = None;
    shown
}

/// Take in a snapshot (or a failure) from the overview query. Returns whether
/// anything visible changed. An identical snapshot leaves the old one in place
/// (the same `Arc`), so nothing re-renders, and hover survives any refresh
/// whose days still include the hovered one.
pub fn land(s: &mut State, result: Result<OverviewPage, String>) -> bool {
    match result {
        Ok(page) => {
            if s.overview.as_deref() == Some(&page) {
                return false;
            }
            if s.hover.is_some_and(|h| h >= page.days.len()) {
                s.hover = None;
            }
            s.overview = Some(Arc::new(page));
            s.error = None;
            true
        }
        Err(e) => {
            if s.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            s.error = Some(e);
            true
        }
    }
}

/// Runs at the start of every frame the app is woken for. Returns true only
/// when something on screen changed: an identical snapshot after a sync that
/// re-read the same files changes nothing and draws nothing.
pub fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    let mut changed = false;

    // A measure switch counting: a frame at a time until it lands, then
    // nothing more, so the window rests again.
    if let Some(c) = s.models.count.as_mut() {
        let start = *c.start.get_or_insert(t);
        let x = ((t - start) / COUNT_SECS).clamp(0.0, 1.0);
        if x >= 1.0 {
            s.models.count = None;
        } else {
            c.progress = 1.0 - (1.0 - x).powi(3);
            tx.wake_at(t + 1.0 / 120.0);
        }
        changed = true;
    }

    // Rune applies a change no input caused at once. A snapshot that answers
    // the user (a page's first, a new range, a card just opened) arrives here
    // a moment after the click, so it asks for its motion back: sections rise,
    // bars grow, springs run. A sync's refresh still lands quietly.
    if let Some(result) = s.overview_query.take() {
        let answers = s.overview.as_ref().map(|p| p.range) != Some(s.range);
        if land(s, result) {
            changed = true;
            if answers {
                tx.animated();
            }
        }
    }
    if let Some(result) = s.models.query.take() {
        let answers = s.models.page.as_ref().map(|p| p.range) != Some(s.models.range);
        if land_models(s, result) {
            changed = true;
            if answers {
                tx.animated();
            }
        }
    }
    if let Some(result) = s.models.card_query.take() {
        let answers = s.models.card.as_ref().is_some_and(|ui| {
            s.models.snap.as_ref().is_none_or(|snap| snap.model != ui.model || snap.range != ui.range || snap.card.is_none())
        });
        if land_card(s, result) {
            changed = true;
            if answers {
                tx.animated();
            }
        }
    }

    if s.shared.running.load(Ordering::SeqCst) {
        let synced = s.shared.synced_at.load(Ordering::SeqCst);
        if synced != s.synced_at {
            s.synced_at = synced;
            changed = true;
        }
        let status = s.shared.status();
        if status != s.status {
            s.status = status;
            changed = true;
        }
    }

    // Ask for the snapshot this range and this generation of data would show;
    // a no-op while that is what was asked for last. Latest-wins: an answer
    // for an older range or generation never lands over a newer one.
    // Only what is on screen is asked for.
    if let Some(store) = s.shared.store.get() {
        let generation = s.shared.generation.load(Ordering::SeqCst);
        let store = Arc::clone(store);
        match (s.page, s.models.card.as_ref()) {
            (Page::Overview, _) => s.overview_query.request_if_changed(&(s.range, generation), move |(range, _)| {
                overview_page(&store, range).map_err(|e| e.to_string())
            }),
            (Page::Models, None) => {
                s.models.query.request_if_changed(&(s.models.range, generation), move |(range, _)| {
                    models_page(&store, range).map_err(|e| e.to_string())
                })
            }
            (Page::Models, Some(card)) => s.models.card_query.request_if_changed(
                &(card.model.clone(), card.range, generation),
                move |(model, range, _)| {
                    let result = model_card(&store, &model, range).map_err(|e| e.to_string());
                    (model, range, result)
                },
            ),
            _ => {}
        }
    }

    changed
}
