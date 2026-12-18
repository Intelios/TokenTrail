//! App state and the per-frame `poll` that brings background results in.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use rune::{Latest, TextEdit, Tx};
use tt_core::pages::model_card::{model_card, ModelCard};
use tt_core::pages::models::{models_page, ModelsPage};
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
    /// Where the list is scrolled to, written by its viewport as it moves, so
    /// coming back from a card puts it where it was.
    pub list_offset: Rc<Cell<f32>>,
    /// The top-6 bar under the pointer, which shows its exact figure.
    pub share_hover: Option<String>,
    query: Latest<Result<ModelsPage, String>>,
    card_query: Latest<CardResult>,
}

/// A page arriving counts its figures up from zero (TT1 took 0.9 s; with
/// the page itself in place in 0.3 s, that tail lingered).
pub const ARRIVE_SECS: f64 = 0.75;
/// A measure switch (TT1's top-6 figures took 1.1 s: the sweep from
/// billions down to dollars is the point).
pub const MEASURE_SECS: f64 = 1.1;
/// A new range.
pub const CHANGE_SECS: f64 = 0.5;
/// A sync that moved what is shown (TT1 re-swept in 0.3 s).
pub const SYNC_SECS: f64 = 0.35;

/// TT1's AnimatedNumber, for every headline figure on screen, by key. A page
/// that arrives counts each figure up from zero; a change counts each from
/// what it showed to its new value on the same ease-out, in its own format,
/// so tokens falling to dollars sweep down through the billions. `poll`
/// drives it a frame at a time and drops it when it lands.
#[derive(Debug, Clone, PartialEq)]
pub struct Counter {
    /// When it began on the window's clock; `poll` sets it on its first frame.
    pub start: Option<f64>,
    pub secs: f64,
    /// Each figure as it read when the count began.
    pub from: HashMap<String, f64>,
    /// A page's arrival: a figure missing from `from` counts up from zero
    /// (otherwise it simply shows its value).
    pub from_zero: bool,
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
            list_offset: Rc::new(Cell::new(0.0)),
            share_hover: None,
            query: Latest::default(),
            card_query: Latest::default(),
        }
    }
}

impl ModelsUi {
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
    /// The figures counting, if a page just arrived or its numbers moved.
    pub counter: Option<Counter>,
    /// The system's Reduce Motion, as the last view saw it: figures then
    /// show their values at once.
    pub reduce_motion: Cell<bool>,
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
            counter: None,
            reduce_motion: Cell::new(false),
            overview_query: Latest::default(),
        }
    }

    /// A figure as it reads right now: part way through a count, its value
    /// otherwise.
    pub fn counted(&self, key: &str, to: f64) -> f64 {
        let Some(c) = self.counter.as_ref().filter(|_| !self.reduce_motion.get()) else { return to };
        let from = match c.from.get(key) {
            Some(&f) => f,
            None if c.from_zero => 0.0,
            None => return to,
        };
        from + (to - from) * c.progress
    }

    /// The figures on screen, by key, as they read right now.
    pub fn figures(&self) -> HashMap<String, f64> {
        self.raw_figures().into_iter().map(|(k, v)| (k.clone(), self.counted(&k, v))).collect()
    }

    /// The figures on screen, by key, at their values.
    fn raw_figures(&self) -> Vec<(String, f64)> {
        match (self.page, self.models.card.as_ref()) {
            (Page::Overview, _) => self.overview.as_deref().map(crate::pages::overview::figures).unwrap_or_default(),
            (Page::Models, None) => {
                self.models.page.as_deref().map(|p| crate::pages::models::figures(p, self.models.measure)).unwrap_or_default()
            }
            (Page::Models, Some(_)) => self.models.card_page().map(crate::pages::model_card::figures).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// A page arriving: its figures count up from zero.
    fn arrive(&mut self) {
        self.counter = Some(Counter { start: None, secs: ARRIVE_SECS, from: HashMap::new(), from_zero: true, progress: 0.0 });
    }

    /// Whether the page now on screen has its numbers to show.
    fn has_figures(&self) -> bool {
        match (self.page, self.models.card.as_ref()) {
            (Page::Overview, _) => self.overview.is_some(),
            (Page::Models, None) => self.models.page.is_some(),
            (Page::Models, Some(_)) => self.models.card_page().is_some(),
            _ => false,
        }
    }

    /// Switch the Models measure, counting every figure from what it shows.
    pub fn set_measure(&mut self, m: Measure) {
        if m == self.models.measure {
            return;
        }
        let from = self.figures();
        self.models.measure = m;
        self.counter = Some(Counter { start: None, secs: MEASURE_SECS, from, from_zero: false, progress: 0.0 });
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
            return;
        }
        if page == self.page {
            return;
        }
        self.page = page;
        // A page whose numbers are already here counts them in now; one still
        // waiting counts them in when they land (`poll`).
        self.counter = None;
        if self.has_figures() {
            self.arrive();
        }
    }

    /// Open `model`'s card at the list's range, from anywhere in the app.
    pub fn open_card(&mut self, model: String) {
        let range = self.models.range;
        self.page = Page::Models;
        self.models.card = Some(CardUi {
            model,
            range,
            running_total: false,
            rolling: false,
            hover: None,
            sort: ProjectSort::Tokens,
        });
        self.counter = None;
        if self.has_figures() {
            self.arrive();
        }
    }

    /// Back to the list, as it was left: scrolled to the same place, with its
    /// measure, search and open leaderboard lines untouched.
    pub fn close_card(&mut self, tx: &mut Tx) {
        if self.models.card.take().is_some() {
            tx.scroll_to_instant("page/models", 0.0, self.models.list_offset.get());
            // The list is simply there again, as it was left: nothing counts.
            self.counter = None;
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
            if s.hover.is_some_and(|h| h >= page.columns().len()) {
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

/// After a snapshot for the page on screen lands: its figures count in from
/// zero if the page just got them, else from `from` (what they showed) on a
/// new range's pace or a sync's.
pub fn settle_count(s: &mut State, shown: bool, first: bool, answers: bool, from: Option<HashMap<String, f64>>) {
    if !shown {
        return;
    }
    if first {
        s.arrive();
    } else if let Some(from) = from {
        // A sync that moved nothing counted leaves a running count alone.
        if s.counter.is_none() && s.raw_figures().iter().all(|(k, v)| from.get(k) == Some(v)) {
            return;
        }
        let secs = if answers { CHANGE_SECS } else { SYNC_SECS };
        s.counter = Some(Counter { start: None, secs, from, from_zero: false, progress: 0.0 });
    }
}

/// Runs at the start of every frame the app is woken for. Returns true only
/// when something on screen changed: an identical snapshot after a sync that
/// re-read the same files changes nothing and draws nothing.
pub fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    let mut changed = false;

    // Figures counting: a frame at a time until they land, then nothing
    // more, so the window rests again. Under Reduce Motion they show their
    // values at once.
    if s.reduce_motion.get() && s.counter.take().is_some() {
        changed = true;
    }
    if let Some(c) = s.counter.as_mut() {
        let start = *c.start.get_or_insert(t);
        let x = ((t - start) / c.secs).clamp(0.0, 1.0);
        // A frame due at the end is the end, whatever the clock's rounding.
        if x >= 1.0 - 1e-9 {
            s.counter = None;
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
    //
    // Its figures count: up from zero when the page arrives with it, from
    // what they showed on a new range or a sync.
    if let Some(result) = s.overview_query.take() {
        let shown = s.page == Page::Overview;
        let first = s.overview.is_none();
        let answers = s.overview.as_ref().map(|p| p.range) != Some(s.range);
        let from = if shown && !first { Some(s.figures()) } else { None };
        if land(s, result) {
            changed = true;
            settle_count(s, shown, first, answers, from);
            if answers {
                tx.animated();
            }
        }
    }
    if let Some(result) = s.models.query.take() {
        let shown = s.page == Page::Models && s.models.card.is_none();
        let first = s.models.page.is_none();
        let answers = s.models.page.as_ref().map(|p| p.range) != Some(s.models.range);
        let from = if shown && !first { Some(s.figures()) } else { None };
        if land_models(s, result) {
            changed = true;
            settle_count(s, shown, first, answers, from);
            if answers {
                tx.animated();
            }
        }
    }
    if let Some(result) = s.models.card_query.take() {
        let shown = s.page == Page::Models && s.models.card.as_ref().is_some_and(|ui| ui.model == result.0);
        let (first, answers) = match (s.models.card.as_ref(), s.models.snap.as_ref()) {
            (Some(ui), Some(snap)) if snap.model == ui.model && snap.card.is_some() => (false, snap.range != ui.range),
            _ => (true, true),
        };
        let from = if shown && !first { Some(s.figures()) } else { None };
        if land_card(s, result) {
            changed = true;
            settle_count(s, shown, first, answers, from);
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
