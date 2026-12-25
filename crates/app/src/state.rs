//! App state and the per-frame `poll` that brings background results in.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use rune::{Latest, TextEdit, Tx};
use tt_core::pages::activity::{activity_page, ActivityPage};
use tt_core::pages::compare::{compare_page, ComparePage, Spend as SpendAmount};
use tt_core::pages::families::{families_page, FamiliesPage};
use tt_core::pages::family::Handover;
use tt_core::pages::family_card::{family_card, FamilyCard};
use tt_core::pages::model_card::{model_card, ModelCard};
use tt_core::pages::models::{models_page, ModelsPage};
use tt_core::pages::overview::{overview_page, OverviewPage, Range};
use tt_core::pages::project_card::{project_card, ProjectCard};
use tt_core::pages::Column;
use tt_core::pages::projects::{projects_page, ProjectsPage};
use tt_core::pages::model_names::names_page;
use tt_core::pages::project_folders::folders_page;
use tt_core::pages::sources::sources_page;
use tt_core::pages::trends::{trends_page, TrendsPage};
use tt_core::pages::character_card::{character_card, CharacterCard};
use tt_core::pages::wackchatter::{
    wackchatter_library, wackchatter_range, WackChatterLibrary, WackChatterRange, WackLibraryState,
};
use tt_core::pages::wackcode::{wackcode_calls, wackcode_page, WackCodeCall, WackCodePage};
use tt_core::store::{Store, StoredHandover};
use tt_core::weights::Weights;

use crate::aurora::Swirl;
use crate::service::{Command, Export, Shared, Status};
use crate::settings::{SettingsUi, Tab};
use crate::view_prefs::{MeasurePref, RangePref, ViewPrefs, WindowSize};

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
    Settings,
}

impl Page {
    /// The nav's words; settings sits apart, at the other end of the header.
    pub const ALL: [Page; 9] = [
        Page::Overview,
        Page::Models,
        Page::Families,
        Page::Projects,
        Page::Trends,
        Page::Activity,
        Page::Compare,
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
            Page::Settings => "settings",
        }
    }
}

/// What the Models page ranks and measures by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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
/// Trends looks further back than the other pages, as TT1's did.
pub const TREND_RANGES: [Range; 4] = [Range::D30, Range::D90, Range::Y1, Range::All];
/// The windows WackCode's ledger page offers.
pub const WACKCODE_RANGES: [Range; 4] = [Range::D7, Range::D30, Range::D90, Range::All];
/// The windows WackChatter offers.
pub const WACKCHATTER_RANGES: [Range; 4] = [Range::D7, Range::D30, Range::D90, Range::All];

/// What the share-over-time ridgeline shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum RidgeMode {
    #[default]
    Models,
    Harnesses,
}

/// How the ridgeline's rows are ordered: by when each first appeared, or
/// by tokens in the range.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum RidgeOrder {
    #[default]
    Debut,
    Tokens,
}

/// The Trends page: its range, its two switches and what is under the
/// pointer. The snapshot holds both ridgelines, so the switches never ask
/// for one.
#[derive(Default)]
pub struct TrendsUi {
    pub range: Range,
    pub mode: RidgeMode,
    pub order: RidgeOrder,
    /// The seat run under the pointer: (seat, run).
    pub seat: Option<(usize, usize)>,
    /// The ridgeline sample under the pointer.
    pub ridge: Option<usize>,
    /// The month (or week) under the pointer.
    pub bucket: Option<usize>,
    pub page: Option<Arc<TrendsPage>>,
    pub error: Option<String>,
    query: Latest<Result<TrendsPage, String>>,
}

impl TrendsUi {
    /// Let go of whatever the pointer was over.
    pub fn unhover(&mut self) {
        self.seat = None;
        self.ridge = None;
        self.bucket = None;
    }
}

/// The Activity page: its peak window, what peak is under the pointer, and
/// its all-time snapshot. The snapshot carries every peak window, so
/// switching windows never asks for one.
#[derive(Default)]
pub struct ActivityUi {
    pub window: Range,
    pub peak: Option<usize>,
    pub page: Option<Arc<ActivityPage>>,
    pub error: Option<String>,
    query: Latest<Result<ActivityPage, String>>,
}

impl ActivityUi {
    pub fn unhover(&mut self) {
        self.peak = None;
    }
}

/// WackCode: its range and snapshot, the purpose in focus, open chats and their
/// call timelines. Local choices never enter a query key; a chat's whole-life
/// timeline is loaded only while that row is open.
#[derive(Default)]
pub struct WackCodeUi {
    pub range: Range,
    pub focus: Option<String>,
    pub hover: Option<usize>,
    pub open: HashSet<String>,
    pub revealed: HashSet<String>,
    pub copied: Option<String>,
    pub calls: HashMap<String, Result<Vec<WackCodeCall>, String>>,
    pub page: Option<Arc<WackCodePage>>,
    pub error: Option<String>,
    query: Latest<Result<WackCodePage, String>>,
    timeline_queries: HashMap<String, Latest<Result<Vec<WackCodeCall>, String>>>,
}

impl WackCodeUi {
    pub fn is_open(&self, session: &str) -> bool {
        self.open.contains(session)
    }

    pub fn toggle_chat(&mut self, session: &str) {
        if self.open.remove(session) {
            self.revealed.remove(session);
            self.timeline_queries.remove(session);
        } else {
            self.open.insert(session.to_string());
        }
    }

    pub fn retry_calls(&mut self, session: &str) {
        self.calls.remove(session);
        self.timeline_queries.remove(session);
    }

    /// Switch the page's range. Open chats and chart hover belong to the old
    /// range; a focused purpose stays until the next snapshot says whether it
    /// still exists.
    pub fn set_range(&mut self, range: Range) {
        if self.range == range {
            return;
        }
        self.range = range;
        self.hover = None;
        self.close_chats();
    }

    fn close_chats(&mut self) {
        self.open.clear();
        self.revealed.clear();
        self.calls.clear();
        self.timeline_queries.clear();
    }

    fn reload_chats(&mut self) {
        self.calls.clear();
        self.timeline_queries.clear();
    }
}

type PortraitBatch = (
    String,
    Vec<(String, u64)>,
    Vec<(String, u64, u32, u32, Vec<u8>)>,
);

/// What a `tokentrail://wackchatter` link asks for. Links come from outside
/// the app, so only the known destination and its two bounded query values are
/// read: other destinations, paths, credentials and parameters are ignored or
/// rejected, as TT1's deep-link router did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WackChatterLink {
    pub library: Option<String>,
    pub character: Option<String>,
}

/// The longest library or character id a link may carry.
const LINK_ID_MAX: usize = 2048;

/// Parse `tokentrail://wackchatter?library=<id>&character=<id>`.
pub fn tokentrail_link(raw: &str) -> Option<WackChatterLink> {
    let url = url::Url::parse(raw).ok()?;
    if url.scheme() != "tokentrail"
        || !url.host_str().is_some_and(|h| h.eq_ignore_ascii_case("wackchatter"))
        || !matches!(url.path(), "" | "/")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let mut library = None;
    let mut character = None;
    let (mut library_seen, mut character_seen) = (false, false);
    for (key, value) in url.query_pairs() {
        let is_library = match key.as_ref() {
            "library" if !library_seen => {
                library_seen = true;
                true
            }
            "character" if !character_seen => {
                character_seen = true;
                false
            }
            _ => continue,
        };
        if value.is_empty() {
            continue;
        }
        if value.chars().count() > LINK_ID_MAX {
            return None;
        }
        if is_library {
            library = Some(value.into_owned());
        } else {
            character = Some(value.into_owned());
        }
    }
    Some(WackChatterLink { library, character })
}

/// Handle a link the OS opened with TokenTrail (`App::on_open_url`). Unknown
/// or malformed links change nothing.
pub fn open_url(s: &mut State, raw: &str, tx: &mut Tx) {
    let Some(link) = tokentrail_link(raw) else { return };
    s.open_wackchatter_link(link, tx);
}

/// The open character card's own view state. Its data lives in
/// `WackChatterUi::snap`.
#[derive(Debug, Clone, PartialEq)]
pub struct CharacterUi {
    pub character: String,
    pub range: Range,
    pub running_total: bool,
    pub rolling: bool,
    /// The column under the pointer on the daily chart.
    pub hover: Option<usize>,
}

impl CharacterUi {
    fn new(character: String, range: Range) -> Self {
        CharacterUi { character, range, running_total: false, rolling: false, hover: None }
    }
}

/// A character's portrait, by library, character and file version.
type PortraitKey = (String, String, u64);
/// Pixels on their way to the UI: width, height, RGBA.
type Image = (u32, u32, Vec<u8>);
type CharacterResult = (String, Range, u64, Result<CharacterCard, String>);

/// A card's portrait in points; it is read at twice that.
pub const PORTRAIT: (u32, u32) = (232, 348);

/// WackChatter: the current library snapshot (when the library's source
/// stamp moves) and the selected range snapshot (when the range or stored
/// usage changes). Hover, focus, show-all and portrait choices are local.
#[derive(Default)]
pub struct WackChatterUi {
    pub range: Range,
    pub library: Option<Arc<WackChatterLibrary>>,
    pub range_snap: Option<Arc<WackChatterRange>>,
    /// The deep link that opened the page, until the user leaves it.
    pub link: Option<WackChatterLink>,
    /// The source stamp the visible library snapshot came from.
    pub library_stamp: u64,
    pub error: Option<String>,
    pub focus: Option<String>,
    pub hover_day: Option<usize>,
    pub hover_bucket: Option<usize>,
    pub hover_hour: Option<u8>,
    pub all_cast: bool,
    pub notice: Option<String>,
    pub open_seq: u64,
    pub portraits: HashMap<PortraitKey, rune::Pixels>,
    pub card: Option<CharacterUi>,
    /// The last character card that landed.
    pub snap: Option<Arc<CharacterCard>>,
    /// The open card's portrait at its own size, sharper than the page's.
    pub portrait: Option<(PortraitKey, rune::Pixels)>,
    card_query: Latest<CharacterResult>,
    card_portrait_query: Latest<(PortraitKey, Option<Image>)>,
    library_query: Latest<(u64, Result<WackChatterLibrary, String>)>,
    range_query: Latest<(Range, u64, Result<WackChatterRange, String>)>,
    portrait_query: Latest<PortraitBatch>,
    portrait_key: Option<(String, Vec<(String, u64)>)>,
    /// Whether the load ahead of the first visit is done (`warm_wackchatter`).
    warmed: bool,
}

impl WackChatterUi {
    pub fn set_range(&mut self, range: Range) {
        if self.range == range {
            return;
        }
        self.range = range;
        self.hover_day = None;
        self.hover_bucket = None;
        self.hover_hour = None;
    }

    /// The open card's snapshot, if one has landed for its character. A range
    /// switch keeps the previous range's numbers up until the new ones land.
    pub fn card_page(&self) -> Option<&CharacterCard> {
        let ui = self.card.as_ref()?;
        self.snap.as_deref().filter(|c| c.character == ui.character)
    }

    /// The open card's portrait, as the library now has it.
    fn card_portrait_key(&self) -> Option<PortraitKey> {
        let (ui, lib) = (self.card.as_ref()?, self.library.as_deref()?);
        let ch = lib.characters.iter().find(|c| c.id == ui.character && c.has_portrait)?;
        Some((lib.id.clone(), ch.id.clone(), ch.portrait_version))
    }
}

fn visible_portrait_keys(s: &State) -> Vec<(String, u64)> {
    let Some(lib) = s.wackchatter.library.as_deref() else { return Vec::new() };
    let Some(range) = s.wackchatter.range_snap.as_deref() else { return Vec::new() };
    let take = if s.wackchatter.all_cast { usize::MAX } else { 17 };
    let mut out = Vec::new();
    for c in range.cast.iter().take(take) {
        if let Some(ch) = lib.characters.iter().find(|x| x.id == c.character_id)
            && ch.has_portrait
        {
            out.push((ch.id.clone(), ch.portrait_version));
        }
    }
    out
}

/// Which quiet comparison fills the side panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompareLens {
    #[default]
    Tape,
    Meet,
    Rhythm,
}

/// The race chart's two readings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RaceMode {
    #[default]
    Daily,
    Running,
}

/// The milestone chart's y-axis scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MilestoneScale {
    #[default]
    Log,
    Linear,
}

/// Which seat the chooser is filling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareSide {
    First,
    Second,
}

/// (canonical first, canonical second, range, spend, result).
type CompareResult = (Option<String>, Option<String>, Range, SpendAmount, Result<ComparePage, String>);

/// Compare: the chosen pair, what the chooser is doing, and the page's local
/// switches. A swap changes only the order these are shown in, never the query.
pub struct CompareUi {
    pub first: Option<String>,
    pub second: Option<String>,
    pub range: Range,
    pub spend: SpendAmount,
    pub lens: CompareLens,
    pub mode: RaceMode,
    pub milestone_scale: MilestoneScale,
    pub choosing: Option<CompareSide>,
    pub search_first: TextEdit,
    pub search_second: TextEdit,
    /// The model under the pointer in either picker, shown in the preview.
    pub preview: Option<String>,
    pub hover: Option<usize>,
    /// The day under the pointer in the milestone race, since first use.
    pub milestone_hover: Option<usize>,
    pub page: Option<Arc<ComparePage>>,
    pub error: Option<String>,
    query: Latest<CompareResult>,
}

impl Default for CompareUi {
    fn default() -> Self {
        CompareUi {
            first: None,
            second: None,
            range: Range::All,
            spend: SpendAmount::Ten,
            lens: CompareLens::Tape,
            mode: RaceMode::Daily,
            milestone_scale: MilestoneScale::Log,
            choosing: Some(CompareSide::First),
            search_first: TextEdit::default(),
            search_second: TextEdit::default(),
            preview: None,
            hover: None,
            milestone_hover: None,
            page: None,
            error: None,
            query: Latest::default(),
        }
    }
}

impl CompareUi {
    /// The two named sides, sorted when both are present so swapping does not
    /// change the query key.
    pub fn pair_key(&self) -> (Option<String>, Option<String>) {
        match (&self.first, &self.second) {
            (Some(a), Some(b)) if b < a => (Some(b.clone()), Some(a.clone())),
            (Some(a), Some(b)) => (Some(a.clone()), Some(b.clone())),
            (Some(a), None) => (Some(a.clone()), None),
            (None, Some(b)) => (Some(b.clone()), None),
            _ => (None, None),
        }
    }

    /// Whether the landed snapshot is shown with its sides exchanged.
    pub fn flipped(&self) -> bool {
        match (self.first.as_deref(), self.page.as_deref().and_then(|p| p.matchup.as_ref())) {
            (Some(first), Some(m)) => first != m.first.model,
            _ => false,
        }
    }

    /// The board to draw, in the order the pair bar currently shows it.
    pub fn matchup(&self) -> Option<tt_core::pages::compare::Matchup> {
        self.page
            .as_deref()
            .and_then(|p| p.matchup.as_ref())
            .map(|m| m.oriented(self.flipped()))
    }
}

/// What the Projects table is ordered by, biggest (or latest) first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ProjectsSort {
    Sessions,
    Calls,
    #[default]
    Tokens,
    Cost,
    Last,
}

/// How a project card lists its sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionSort {
    #[default]
    Recent,
    Biggest,
}

/// The open project card's own view state. Its data lives in `ProjectsUi::snap`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectCardUi {
    /// As it was opened (any folder that counts under the project).
    pub project: String,
    pub range: Range,
    pub running_total: bool,
    pub rolling: bool,
    pub hover: Option<usize>,
    pub sessions: SessionSort,
    /// The swatches are open under the title.
    pub picking: bool,
    /// The stack tags show their × and the suggestions.
    pub editing: bool,
    /// What was copied last (the path, or a session id): its button reads "copied".
    pub copied: Option<String>,
}

impl ProjectCardUi {
    fn new(project: String, range: Range) -> Self {
        ProjectCardUi {
            project,
            range,
            running_total: false,
            rolling: false,
            hover: None,
            sessions: SessionSort::Recent,
            picking: false,
            editing: false,
            copied: None,
        }
    }
}

/// The last project card snapshot that landed, as `CardSnap`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSnap {
    pub project: String,
    pub range: Range,
    pub card: Option<Arc<ProjectCard>>,
}

/// (project, range, commands written when it was asked for, result).
type ProjectCardResult = (String, Range, u64, Result<Option<ProjectCard>, String>);

/// The Projects page and its cards.
pub struct ProjectsUi {
    pub range: Range,
    pub sort: ProjectsSort,
    /// Only projects tagged this, in the chart and the table.
    pub stack: Option<String>,
    pub search: TextEdit,
    /// Grey every project without a pin, in the chart.
    pub highlight_pinned: bool,
    /// The chart column under the pointer.
    pub hover: Option<usize>,
    /// The table row under the pointer: its project lights up in the chart.
    pub row_hover: Option<String>,
    /// The project whose swatches are open in the table.
    pub picking: Option<String>,
    /// The open card's "add a tag" field.
    pub tag: TextEdit,
    pub page: Option<Arc<ProjectsPage>>,
    pub error: Option<String>,
    pub card: Option<ProjectCardUi>,
    pub snap: Option<ProjectSnap>,
    /// Pins (`None`: back to auto) and stacks sent to the service but not yet
    /// in a snapshot, by project, with the command's number: what the view
    /// shows in the meantime, so a click answers in its own frame.
    pub pending_pins: HashMap<String, (u64, Option<String>)>,
    pub pending_stacks: HashMap<String, (u64, Vec<String>)>,
    query: Latest<(u64, Result<ProjectsPage, String>)>,
    card_query: Latest<ProjectCardResult>,
}

impl Default for ProjectsUi {
    fn default() -> Self {
        ProjectsUi {
            range: Range::All,
            sort: ProjectsSort::Tokens,
            stack: None,
            search: TextEdit::default(),
            highlight_pinned: false,
            hover: None,
            row_hover: None,
            picking: None,
            tag: TextEdit::default(),
            page: None,
            error: None,
            card: None,
            snap: None,
            pending_pins: HashMap::new(),
            pending_stacks: HashMap::new(),
            query: Latest::default(),
            card_query: Latest::default(),
        }
    }
}

impl ProjectsUi {
    /// The open card's snapshot, if one has landed for its project.
    pub fn card_page(&self) -> Option<&ProjectCard> {
        let (ui, snap) = (self.card.as_ref()?, self.snap.as_ref()?);
        if snap.project == ui.project { snap.card.as_deref() } else { None }
    }

    /// Whether the open card's project turned out to have no visible usage.
    pub fn card_missing(&self) -> bool {
        match (self.card.as_ref(), self.snap.as_ref()) {
            (Some(ui), Some(snap)) => snap.project == ui.project && snap.range == ui.range && snap.card.is_none(),
            _ => false,
        }
    }

    /// A project's pin as shown: one just picked, else the stored one.
    pub fn pin_of<'a>(&'a self, project: &str, stored: Option<&'a str>) -> Option<&'a str> {
        match self.pending_pins.get(project) {
            Some((_, pin)) => pin.as_deref(),
            None => stored,
        }
    }

    /// A project's stack as shown: one just edited, else the stored one.
    pub fn stack_of<'a>(&'a self, project: &str, stored: &'a [String]) -> &'a [String] {
        match self.pending_stacks.get(project) {
            Some((_, stack)) => stack,
            None => stored,
        }
    }

    /// Drop what a snapshot asked for after `applied` commands now shows.
    /// Whether anything shown changed.
    pub(crate) fn settle_pending(&mut self, applied: u64) -> bool {
        let before = self.pending_pins.len() + self.pending_stacks.len();
        self.pending_pins.retain(|_, (seq, _)| *seq > applied);
        self.pending_stacks.retain(|_, (seq, _)| *seq > applied);
        self.pending_pins.len() + self.pending_stacks.len() != before
    }
}

/// Where the user was: a page's list, or one of its cards.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    Page(Page),
    Model { model: String, range: Range },
    Project { project: String, range: Range },
    Family { family: String, range: Range },
    Character { character: String, range: Range },
}

/// A place in the back history, with how far down it was scrolled.
#[derive(Debug, Clone, PartialEq)]
pub struct Visit {
    pub place: Place,
    pub offset: f32,
}

/// How far back Back reaches.
const HISTORY: usize = 20;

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
    /// Only models with open or closed weights, or every model. Not kept
    /// between launches: the page opens on all of them.
    pub show: Option<Weights>,
    /// Leaderboard group lines that are open, by `FeedItem::key`.
    pub open: HashSet<String>,
    pub page: Option<Arc<ModelsPage>>,
    pub error: Option<String>,
    pub card: Option<CardUi>,
    pub snap: Option<CardSnap>,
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
            show: None,
            open: HashSet::new(),
            page: None,
            error: None,
            card: None,
            snap: None,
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

/// How a family card's project list is ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FamilyProjectSort {
    #[default]
    Tokens,
    Cost,
}

/// Which handover story the editor is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoverEditMode {
    Auto,
    Manual,
}

/// A family card's handover edits, kept as a draft until `done`.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoverEdit {
    pub mode: HandoverEditMode,
    /// All-time rows: the effective list when automatic, the draft when manual.
    pub rows: Vec<Handover>,
    pub dirty: bool,
    /// The row whose date is being typed; the text lives in `FamilyCardUi`.
    pub date_editing: Option<String>,
    /// The row waiting for a click on the chart.
    pub pick: Option<String>,
}

/// The open family card's own view state. Its data lives in `FamiliesUi::snap`.
#[derive(Debug, Clone, PartialEq)]
pub struct FamilyCardUi {
    pub family: String,
    pub range: Range,
    pub handovers: bool,
    pub running_total: bool,
    pub rolling: bool,
    /// The day under the pointer on the daily chart.
    pub hover: Option<usize>,
    pub project_sort: FamilyProjectSort,
    pub search: TextEdit,
    pub handover_date: TextEdit,
    pub handover_edit: Option<HandoverEdit>,
}

impl FamilyCardUi {
    fn new(family: String, range: Range) -> Self {
        FamilyCardUi {
            family,
            range,
            handovers: true,
            running_total: true,
            rolling: false,
            hover: None,
            project_sort: FamilyProjectSort::Tokens,
            search: TextEdit::default(),
            handover_date: TextEdit::default(),
            handover_edit: None,
        }
    }
}

fn sort_handovers(rows: &mut [Handover]) {
    rows.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.model.cmp(&b.model)));
}

fn utc_today() -> String {
    jiff::Timestamp::now()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date()
        .to_string()
}

/// The last family-card snapshot that landed, and which family and range it is for.
#[derive(Debug, Clone, PartialEq)]
pub struct FamilyCardSnap {
    pub family: String,
    pub range: Range,
    pub card: Option<Arc<FamilyCard>>,
}

type FamilyCardResult = (String, Range, Result<Option<FamilyCard>, String>);

/// The Families list and its cards.
pub struct FamiliesUi {
    pub range: Range,
    pub measure: Measure,
    /// Families whose inline model line is open.
    pub open: HashSet<String>,
    pub page: Option<Arc<FamiliesPage>>,
    pub error: Option<String>,
    pub card: Option<FamilyCardUi>,
    pub snap: Option<FamilyCardSnap>,
    /// The share segment under the pointer.
    pub share_hover: Option<String>,
    /// The model activity cell under the pointer: (model, bucket).
    pub strip_hover: Option<(String, usize)>,
    query: Latest<Result<FamiliesPage, String>>,
    card_query: Latest<FamilyCardResult>,
}

impl Default for FamiliesUi {
    fn default() -> Self {
        FamiliesUi {
            range: Range::All,
            measure: Measure::Tokens,
            open: HashSet::new(),
            page: None,
            error: None,
            card: None,
            snap: None,
            share_hover: None,
            strip_hover: None,
            query: Latest::default(),
            card_query: Latest::default(),
        }
    }
}

impl FamiliesUi {
    pub fn card_page(&self) -> Option<&FamilyCard> {
        let (ui, snap) = (self.card.as_ref()?, self.snap.as_ref()?);
        if snap.family == ui.family { snap.card.as_deref() } else { None }
    }

    pub fn card_missing(&self) -> bool {
        match (self.card.as_ref(), self.snap.as_ref()) {
            (Some(ui), Some(snap)) => snap.family == ui.family && snap.range == ui.range && snap.card.is_none(),
            _ => false,
        }
    }
}

/// The key of the page's scroll viewport: each view keeps its own position.
pub fn scroll_key(s: &State) -> String {
    match s.place() {
        Place::Model { model, .. } => format!("page/models/card/{model}"),
        Place::Project { project, .. } => format!("page/projects/card/{project}"),
        Place::Family { family, .. } => format!("page/families/card/{family}"),
        Place::Character { character, .. } => format!("page/wackchatter/card/{character}"),
        Place::Page(page) => format!("page/{}", page.label()),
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
    pub families: FamiliesUi,
    pub projects: ProjectsUi,
    pub trends: TrendsUi,
    pub activity: ActivityUi,
    pub compare: CompareUi,
    pub wackcode: WackCodeUi,
    pub wackchatter: WackChatterUi,
    pub settings: SettingsUi,
    /// Where the page is scrolled to, written by its viewport as it moves, so
    /// Back puts a view where it was.
    pub offset: Rc<Cell<f32>>,
    /// Where Back goes: the places the user came through by a link, newest
    /// last. A nav word starts it over.
    pub history: Vec<Visit>,
    /// The figures counting, if a page just arrived or its numbers moved.
    pub counter: Option<Counter>,
    /// The system's Reduce Motion, as the last view saw it: figures then
    /// show their values at once.
    pub reduce_motion: Cell<bool>,
    /// The moving colour behind the page, shared with the pass that draws it.
    pub swirl: Rc<Swirl>,
    /// The last normal content size the window reported, for the next launch.
    window_size: Option<WindowSize>,
    pub(crate) remembered: ViewPrefs,
    overview_query: Latest<Result<OverviewPage, String>>,
}

impl State {
    #[cfg(test)]
    pub fn new(shared: Arc<Shared>) -> Self {
        Self::with_prefs(shared, rune::prefs::Prefs::memory())
    }

    pub fn with_prefs(shared: Arc<Shared>, prefs: rune::prefs::Prefs) -> Self {
        let saved = ViewPrefs::load(&prefs);
        let remembered = ViewPrefs::start(prefs);
        let models = ModelsUi {
            range: saved.range(RangePref::Models),
            measure: saved.measure(MeasurePref::Models),
            ..ModelsUi::default()
        };
        let families = FamiliesUi {
            range: saved.range(RangePref::Families),
            measure: saved.measure(MeasurePref::Families),
            ..FamiliesUi::default()
        };
        let projects = ProjectsUi {
            range: saved.range(RangePref::Projects),
            highlight_pinned: saved.highlight_pinned(),
            ..ProjectsUi::default()
        };
        let trends = TrendsUi { range: saved.range(RangePref::Trends), ..TrendsUi::default() };
        let activity = ActivityUi { window: saved.range(RangePref::PeakWindow), ..ActivityUi::default() };
        let compare = CompareUi { range: saved.range(RangePref::Compare), ..CompareUi::default() };
        let wackcode = WackCodeUi { range: saved.range(RangePref::WackCode), ..WackCodeUi::default() };
        let wackchatter = WackChatterUi { range: saved.range(RangePref::WackChatter), ..WackChatterUi::default() };
        State {
            shared,
            page: Page::Overview,
            range: saved.range(RangePref::Overview),
            overview: None,
            hover: None,
            synced_at: 0,
            status: Status::Opening,
            error: None,
            models,
            families,
            projects,
            trends,
            activity,
            compare,
            wackcode,
            wackchatter,
            settings: SettingsUi::default(),
            offset: Rc::new(Cell::new(0.0)),
            history: Vec::new(),
            counter: None,
            reduce_motion: Cell::new(false),
            swirl: Rc::default(),
            window_size: None,
            remembered,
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

    /// How far an arriving page has grown geometry that fills with its count:
    /// the count's progress while a page counts up from zero, 1 otherwise (a
    /// landed page, a measure/range/sync count, or Reduce Motion).
    pub fn arrival_progress(&self) -> f64 {
        match self.counter.as_ref().filter(|_| !self.reduce_motion.get()) {
            Some(c) if c.from_zero => c.progress,
            _ => 1.0,
        }
    }

    /// The figures on screen, by key, as they read right now.
    pub fn figures(&self) -> HashMap<String, f64> {
        self.raw_figures().into_iter().map(|(k, v)| (k.clone(), self.counted(&k, v))).collect()
    }

    /// The figures on screen, by key, at their values.
    fn raw_figures(&self) -> Vec<(String, f64)> {
        match self.place() {
            Place::Page(Page::Overview) => self.overview.as_deref().map(crate::pages::overview::figures).unwrap_or_default(),
            Place::Page(Page::Models) => {
                self.models.page.as_deref().map(|p| crate::pages::models::figures(p, self.models.measure, self.models.show)).unwrap_or_default()
            }
            Place::Model { .. } => self.models.card_page().map(crate::pages::model_card::figures).unwrap_or_default(),
            Place::Page(Page::Families) => self
                .families
                .page
                .as_deref()
                .map(|p| crate::pages::families::figures(p, self.families.measure))
                .unwrap_or_default(),
            Place::Family { .. } => self.families.card_page().map(crate::pages::family_card::figures).unwrap_or_default(),
            Place::Page(Page::Projects) => {
                self.projects.page.as_deref().map(|p| crate::pages::projects::figures(p, &self.projects)).unwrap_or_default()
            }
            Place::Project { .. } => self.projects.card_page().map(crate::pages::project_card::figures).unwrap_or_default(),
            Place::Page(Page::Trends) => self.trends.page.as_deref().map(crate::pages::trends::figures).unwrap_or_default(),
            Place::Page(Page::Activity) => self
                .activity
                .page
                .as_deref()
                .map(|p| crate::pages::activity::figures(p, self.activity.window))
                .unwrap_or_default(),
            Place::Page(Page::Compare) => self
                .compare
                .page
                .as_deref()
                .map(|p| crate::pages::compare::figures(p, self.compare.flipped()))
                .unwrap_or_default(),
            Place::Page(Page::WackCode) => self
                .wackcode
                .page
                .as_deref()
                .map(crate::pages::wackcode::figures)
                .unwrap_or_default(),
            Place::Page(Page::WackChatter) => match (self.wackchatter.library.as_deref(), self.wackchatter.range_snap.as_deref()) {
                (Some(lib), Some(range)) => crate::pages::wackchatter::figures(lib, range),
                _ => Vec::new(),
            },
            Place::Character { .. } => self.wackchatter.card_page().map(crate::pages::character_card::figures).unwrap_or_default(),
            // Settings' figures are there to be read, not arrived at.
            Place::Page(Page::Settings) => Vec::new(),
        }
    }

    /// A page arriving: its figures count up from zero.
    fn arrive(&mut self) {
        self.counter = Some(Counter { start: None, secs: ARRIVE_SECS, from: HashMap::new(), from_zero: true, progress: 0.0 });
    }

    /// Whether the page now on screen has its numbers to show.
    fn has_figures(&self) -> bool {
        match self.place() {
            Place::Page(Page::Overview) => self.overview.is_some(),
            Place::Page(Page::Models) => self.models.page.is_some(),
            Place::Model { .. } => self.models.card_page().is_some(),
            Place::Page(Page::Families) => self.families.page.is_some(),
            Place::Family { .. } => self.families.card_page().is_some(),
            Place::Page(Page::Projects) => self.projects.page.is_some(),
            Place::Project { .. } => self.projects.card_page().is_some(),
            Place::Page(Page::Trends) => self.trends.page.is_some(),
            Place::Page(Page::Activity) => self.activity.page.is_some(),
            Place::Page(Page::Compare) => self
                .compare
                .page
                .as_ref()
                .is_some_and(|p| p.matchup.is_some()),
            Place::Page(Page::WackCode) => self.wackcode.page.is_some(),
            Place::Page(Page::WackChatter) => self.wackchatter.library.as_ref().is_some_and(|l| {
                l.state != WackLibraryState::Ready || self.wackchatter.range_snap.is_some()
            }),
            Place::Character { .. } => self.wackchatter.card_page().is_some(),
            Place::Page(Page::Settings) => false,
        }
    }

    /// Where the user is.
    pub fn place(&self) -> Place {
        let card = match self.page {
            Page::Models => {
                self.models.card.as_ref().map(|c| Place::Model { model: c.model.clone(), range: c.range })
            }
            Page::Projects => {
                self.projects.card.as_ref().map(|c| Place::Project { project: c.project.clone(), range: c.range })
            }
            Page::Families => {
                self.families.card.as_ref().map(|c| Place::Family { family: c.family.clone(), range: c.range })
            }
            Page::WackChatter => {
                self.wackchatter.card.as_ref().map(|c| Place::Character { character: c.character.clone(), range: c.range })
            }
            _ => None,
        };
        card.unwrap_or(Place::Page(self.page))
    }

    /// Filter the Projects page by a stack tag (or none), counting its
    /// figures from what they showed.
    pub fn set_stack_filter(&mut self, tag: Option<String>) {
        if self.projects.stack == tag {
            return;
        }
        let from = self.figures();
        self.projects.stack = tag;
        self.projects.hover = None;
        self.counter = Some(Counter { start: None, secs: CHANGE_SECS, from, from_zero: false, progress: 0.0 });
    }

    /// Pin a project's colour (`None`: back to auto). It shows at once; the
    /// service writes it a moment later.
    pub fn pin_project(&mut self, project: &str, color: Option<String>) {
        let seq = self.shared.send(Command::PinProjectColor { project: project.to_string(), color: color.clone() });
        self.projects.pending_pins.insert(project.to_string(), (seq, color));
    }

    /// Replace a project's stack tags, as `pin_project`.
    pub fn set_project_stack(&mut self, project: &str, stack: Vec<String>) {
        let seq = self.shared.send(Command::SetProjectStack { project: project.to_string(), stack: stack.clone() });
        self.projects.pending_stacks.insert(project.to_string(), (seq, stack));
    }

    /// Switch the Models measure, counting every figure from what it shows.
    pub fn set_measure(&mut self, m: Measure) {
        if m == self.models.measure {
            return;
        }
        let from = self.figures();
        self.models.measure = m;
        self.remembered.set_measure(MeasurePref::Models, m);
        self.counter = Some(Counter { start: None, secs: MEASURE_SECS, from, from_zero: false, progress: 0.0 });
    }

    /// Narrow the Models page to open or closed weights (`None`: every
    /// model), counting its figures from what they showed.
    pub fn set_models_show(&mut self, show: Option<Weights>) {
        if self.models.show == show {
            return;
        }
        let from = self.figures();
        self.models.show = show;
        self.models.share_hover = None;
        self.counter = Some(Counter { start: None, secs: CHANGE_SECS, from, from_zero: false, progress: 0.0 });
    }

    pub fn set_models_range(&mut self, range: Range) {
        if self.models.range == range {
            return;
        }
        self.models.range = range;
        self.remembered.set_range(RangePref::Models, range);
    }

    pub fn set_model_card_range(&mut self, range: Range) {
        let Some(card) = self.models.card.as_mut().filter(|card| card.range != range) else { return };
        card.range = range;
        self.models.range = range;
        self.remembered.set_range(RangePref::Models, range);
    }

    /// Switch the Families measure, counting every figure from what it shows.
    pub fn set_families_measure(&mut self, m: Measure) {
        if m == self.families.measure {
            return;
        }
        let from = self.figures();
        self.families.measure = m;
        self.families.share_hover = None;
        self.remembered.set_measure(MeasurePref::Families, m);
        self.counter = Some(Counter { start: None, secs: MEASURE_SECS, from, from_zero: false, progress: 0.0 });
    }

    pub fn set_families_range(&mut self, range: Range) {
        if self.families.range == range {
            return;
        }
        self.families.range = range;
        self.families.share_hover = None;
        self.remembered.set_range(RangePref::Families, range);
    }

    pub fn set_family_card_range(&mut self, range: Range) {
        let Some(card) = self.families.card.as_mut().filter(|card| card.range != range) else { return };
        card.range = range;
        card.hover = None;
        self.families.range = range;
        self.remembered.set_range(RangePref::Families, range);
    }

    /// Open the family card's handover editor on the story it is showing.
    pub fn open_handover_editor(&mut self) {
        let Some(card) = self.families.card_page() else {
            return;
        };
        if card.is_other {
            return;
        }
        let (mode, rows) = if card.handovers_manual {
            (HandoverEditMode::Manual, card.manual_handovers.clone())
        } else {
            (HandoverEditMode::Auto, card.auto_handovers.clone())
        };
        let Some(ui) = self.families.card.as_mut() else {
            return;
        };
        ui.handovers = true;
        ui.handover_edit = Some(HandoverEdit {
            mode,
            rows,
            dirty: false,
            date_editing: None,
            pick: None,
        });
    }

    /// Close the handover editor. `save` writes the draft when it changed.
    pub fn close_handover_editor(&mut self, save: bool) {
        let Some(ui) = self.families.card.as_mut() else {
            return;
        };
        let Some(edit) = ui.handover_edit.take() else {
            return;
        };
        if !save || !edit.dirty {
            return;
        }
        let family = ui.family.clone();
        let custom = edit.mode == HandoverEditMode::Manual;
        let handovers = if custom {
            edit.rows
                .into_iter()
                .map(|h| StoredHandover {
                    model: h.model,
                    date: h.date,
                })
                .collect()
        } else {
            Vec::new()
        };
        self.shared.send(Command::SetFamilyHandovers {
            family,
            custom,
            handovers,
        });
    }

    /// Turn the automatic list into an editable manual one.
    pub fn customize_handovers(&mut self) {
        let Some(card) = self.families.card_page() else {
            return;
        };
        let auto = card.auto_handovers.clone();
        let Some(edit) = self
            .families
            .card
            .as_mut()
            .and_then(|ui| ui.handover_edit.as_mut())
        else {
            return;
        };
        if edit.mode == HandoverEditMode::Manual {
            return;
        }
        edit.mode = HandoverEditMode::Manual;
        edit.rows = auto;
        edit.dirty = true;
        edit.date_editing = None;
        edit.pick = None;
    }

    /// Seed the manual list with every model's first recorded day.
    pub fn use_first_day_handovers(&mut self) {
        let Some(card) = self.families.card_page() else {
            return;
        };
        let mut rows: Vec<Handover> = card
            .model_starts
            .iter()
            .filter_map(|m| {
                Some(Handover {
                    date: m.first_date.clone()?,
                    model: m.model.clone(),
                })
            })
            .collect();
        sort_handovers(&mut rows);
        let Some(edit) = self
            .families
            .card
            .as_mut()
            .and_then(|ui| ui.handover_edit.as_mut())
        else {
            return;
        };
        edit.mode = HandoverEditMode::Manual;
        edit.rows = rows;
        edit.dirty = true;
        edit.date_editing = None;
        edit.pick = None;
    }

    /// Put the editor back on the automatic story.
    pub fn reset_handovers_to_auto(&mut self) {
        let Some(card) = self.families.card_page() else {
            return;
        };
        let auto = card.auto_handovers.clone();
        let Some(edit) = self
            .families
            .card
            .as_mut()
            .and_then(|ui| ui.handover_edit.as_mut())
        else {
            return;
        };
        edit.mode = HandoverEditMode::Auto;
        edit.rows = auto;
        edit.dirty = true;
        edit.date_editing = None;
        edit.pick = None;
    }

    /// Add a model to the manual list at its first recorded day.
    pub fn add_handover_model(&mut self, model: String) {
        let Some(card) = self.families.card_page() else {
            return;
        };
        let Some(first) = card
            .model_starts
            .iter()
            .find(|m| m.model == model)
            .and_then(|m| m.first_date.clone())
        else {
            return;
        };
        let Some(edit) = self
            .families
            .card
            .as_mut()
            .and_then(|ui| ui.handover_edit.as_mut())
        else {
            return;
        };
        if edit.rows.iter().any(|h| h.model == model) {
            return;
        }
        edit.mode = HandoverEditMode::Manual;
        edit.rows.push(Handover { date: first, model });
        sort_handovers(&mut edit.rows);
        edit.dirty = true;
        edit.date_editing = None;
        edit.pick = None;
    }

    /// Set one manual row back to that model's first recorded day.
    pub fn use_first_day_handover(&mut self, model: &str) {
        let Some(card) = self.families.card_page() else {
            return;
        };
        let Some(first) = card
            .model_starts
            .iter()
            .find(|m| m.model == model)
            .and_then(|m| m.first_date.clone())
        else {
            return;
        };
        let Some(edit) = self
            .families
            .card
            .as_mut()
            .and_then(|ui| ui.handover_edit.as_mut())
        else {
            return;
        };
        if edit.mode != HandoverEditMode::Manual {
            return;
        }
        if let Some(row) = edit.rows.iter_mut().find(|h| h.model == model) {
            row.date = first;
            sort_handovers(&mut edit.rows);
            edit.dirty = true;
            edit.date_editing = None;
            edit.pick = None;
        }
    }

    pub fn remove_handover_model(&mut self, model: &str) {
        let Some(edit) = self
            .families
            .card
            .as_mut()
            .and_then(|ui| ui.handover_edit.as_mut())
        else {
            return;
        };
        // Removing an automatic marker is the first manual correction.
        if edit.mode == HandoverEditMode::Auto {
            edit.mode = HandoverEditMode::Manual;
            edit.dirty = true;
        }
        let before = edit.rows.len();
        edit.rows.retain(|h| h.model != model);
        if edit.rows.len() != before {
            edit.dirty = true;
        }
        if edit.date_editing.as_deref() == Some(model) {
            edit.date_editing = None;
        }
        if edit.pick.as_deref() == Some(model) {
            edit.pick = None;
        }
    }

    pub fn start_handover_date_edit(&mut self, model: &str) {
        let Some(ui) = self.families.card.as_mut() else {
            return;
        };
        let Some(edit) = ui.handover_edit.as_mut() else {
            return;
        };
        if edit.mode != HandoverEditMode::Manual {
            return;
        }
        let Some(row) = edit.rows.iter().find(|h| h.model == model) else {
            return;
        };
        let date = row.date.clone();
        edit.date_editing = Some(model.to_string());
        edit.pick = None;
        ui.handover_date = TextEdit::new(date);
    }

    pub fn commit_handover_date(&mut self) {
        let Some(ui) = self.families.card.as_mut() else {
            return;
        };
        let Some(model) = ui
            .handover_edit
            .as_mut()
            .and_then(|edit| edit.date_editing.take())
        else {
            return;
        };
        let text = ui.handover_date.text.clone();
        let Ok(parsed) = text.trim().parse::<jiff::civil::Date>() else {
            if let Some(edit) = ui.handover_edit.as_mut() {
                edit.date_editing = Some(model);
            }
            return;
        };
        let date = parsed.to_string();
        if date > utc_today() {
            if let Some(edit) = ui.handover_edit.as_mut() {
                edit.date_editing = Some(model);
            }
            return;
        }
        let Some(edit) = ui.handover_edit.as_mut() else {
            return;
        };
        if let Some(row) = edit.rows.iter_mut().find(|h| h.model == model) {
            row.date = date;
            sort_handovers(&mut edit.rows);
            edit.dirty = true;
        }
    }

    pub fn cancel_handover_date_edit(&mut self) {
        if let Some(edit) = self
            .families
            .card
            .as_mut()
            .and_then(|ui| ui.handover_edit.as_mut())
        {
            edit.date_editing = None;
        }
    }

    pub fn arm_handover_pick(&mut self, model: &str) {
        let Some(edit) = self
            .families
            .card
            .as_mut()
            .and_then(|ui| ui.handover_edit.as_mut())
        else {
            return;
        };
        if edit.mode != HandoverEditMode::Manual {
            return;
        }
        if edit.rows.iter().any(|h| h.model == model) {
            edit.pick = (edit.pick.as_deref() != Some(model)).then(|| model.to_string());
            edit.date_editing = None;
        }
    }

    /// Place the armed model on the day under the chart pointer.
    pub fn place_handover_hover(&mut self) {
        let f = &mut self.families;
        let Some(ui) = f.card.as_mut() else {
            return;
        };
        let Some(edit) = ui.handover_edit.as_mut() else {
            return;
        };
        if edit.mode != HandoverEditMode::Manual {
            return;
        }
        let Some(model) = edit.pick.clone() else {
            return;
        };
        let Some(k) = ui.hover else {
            return;
        };
        let Some(card) = f.snap.as_ref().and_then(|s| s.card.as_deref()) else {
            return;
        };
        let cols = card.columns_for(&edit.rows);
        let Some(col) = cols.get(k) else {
            return;
        };
        let i = match *col {
            Column::Day(i) => i,
            Column::Quiet { first, days } => first + days - 1,
        };
        let Some(date) = card.days.get(i).map(|d| d.date.clone()) else {
            return;
        };
        if let Some(row) = edit.rows.iter_mut().find(|h| h.model == model) {
            row.date = date;
            sort_handovers(&mut edit.rows);
            edit.dirty = true;
        }
        edit.pick = None;
    }

    pub fn set_projects_range(&mut self, range: Range) {
        if self.projects.range == range {
            return;
        }
        self.projects.range = range;
        self.projects.hover = None;
        self.projects.row_hover = None;
        self.remembered.set_range(RangePref::Projects, range);
    }

    pub fn set_project_card_range(&mut self, range: Range) {
        let Some(card) = self.projects.card.as_mut().filter(|card| card.range != range) else { return };
        card.range = range;
        self.projects.range = range;
        self.remembered.set_range(RangePref::Projects, range);
    }

    pub fn toggle_highlight_pinned(&mut self) {
        self.projects.highlight_pinned = !self.projects.highlight_pinned;
        self.remembered.set_highlight_pinned(self.projects.highlight_pinned);
    }

    pub fn set_trends_range(&mut self, range: Range) {
        if self.trends.range == range {
            return;
        }
        self.trends.range = range;
        self.trends.unhover();
        self.remembered.set_range(RangePref::Trends, range);
    }

    pub fn set_compare_range(&mut self, range: Range) {
        if self.compare.range == range {
            return;
        }
        self.compare.range = range;
        self.compare.hover = None;
        self.compare.milestone_hover = None;
        self.remembered.set_range(RangePref::Compare, range);
    }

    pub fn set_wackcode_range(&mut self, range: Range) {
        if self.wackcode.range == range {
            return;
        }
        self.wackcode.set_range(range);
        self.remembered.set_range(RangePref::WackCode, range);
    }

    pub fn set_wackchatter_range(&mut self, range: Range) {
        if self.wackchatter.range == range {
            return;
        }
        self.wackchatter.set_range(range);
        self.remembered.set_range(RangePref::WackChatter, range);
    }

    pub fn set_character_range(&mut self, range: Range) {
        let Some(card) = self.wackchatter.card.as_mut().filter(|card| card.range != range) else { return };
        card.range = range;
        self.set_wackchatter_range(range);
    }

    /// Switch Peak days' window. Every window is already in the snapshot, so
    /// the click answers at once; its figures count from the old window's.
    pub fn set_peak_window(&mut self, window: Range) {
        if self.activity.window == window {
            return;
        }
        let from = self.figures();
        self.activity.window = window;
        self.activity.unhover();
        self.remembered.set_range(RangePref::PeakWindow, window);
        self.counter = Some(Counter { start: None, secs: CHANGE_SECS, from, from_zero: false, progress: 0.0 });
    }

    pub fn set_waker(&mut self, waker: rune::Waker) {
        self.overview_query.set_waker(waker.clone());
        self.models.query.set_waker(waker.clone());
        self.models.card_query.set_waker(waker.clone());
        self.families.query.set_waker(waker.clone());
        self.families.card_query.set_waker(waker.clone());
        self.projects.query.set_waker(waker.clone());
        self.projects.card_query.set_waker(waker.clone());
        self.trends.query.set_waker(waker.clone());
        self.activity.query.set_waker(waker.clone());
        self.compare.query.set_waker(waker.clone());
        self.wackcode.query.set_waker(waker.clone());
        self.wackchatter.library_query.set_waker(waker.clone());
        self.wackchatter.range_query.set_waker(waker.clone());
        self.wackchatter.portrait_query.set_waker(waker.clone());
        self.wackchatter.card_query.set_waker(waker.clone());
        self.wackchatter.card_portrait_query.set_waker(waker.clone());
        self.settings.names_query.set_waker(waker.clone());
        self.settings.folders_query.set_waker(waker.clone());
        self.settings.sources_query.set_waker(waker.clone());
        self.shared.set_waker(waker);
    }

    /// Keep the latest normal size; zoomed, full-screen and minimised reports
    /// leave the last normal one in place. Nothing on screen depends on this.
    pub fn note_window_geometry(&mut self, geometry: rune::WindowGeometry) -> bool {
        if let Some(size) = WindowSize::from_report(
            geometry.physical_size,
            geometry.scale_factor,
            geometry.has_output,
            geometry.maximized,
            geometry.full_screen,
        ) {
            self.window_size = Some(size);
        }
        false
    }

    /// Wait for queued view-choice saves before the app leaves. The window's
    /// last normal size goes in first, when the window ever reported one.
    pub fn flush_prefs(&mut self) {
        if let Some(size) = self.window_size.take() {
            self.remembered.set_window_size(size);
        }
        self.remembered.flush();
    }

    pub fn set_range(&mut self, range: Range) {
        if self.range != range {
            self.range = range;
            self.hover = None;
            self.remembered.set_range(RangePref::Overview, range);
        }
    }

    /// Show `page` from the nav. A card left open — on this page, or on the
    /// page being left — goes back to the list fresh at the top, unlike
    /// "← all models", which keeps the list where it was scrolled. The back
    /// history starts over.
    pub fn go(&mut self, page: Page, tx: &mut Tx) {
        // Any nav word leaves a deep link behind; the link handler sets its own
        // after `go`.
        self.wackchatter.link = None;
        if page == self.page {
            if self.place() != Place::Page(page) {
                self.history.clear();
                self.leave();
                self.offset.set(0.0);
                tx.scroll_to_instant(format!("page/{}", page.label()), 0.0, 0.0);
                self.counter = None;
            }
            return;
        }
        // Leaving a card for another page: coming back shows the list at its
        // top, as this page's own nav word would have.
        if self.place() != Place::Page(self.page) {
            let leaving = self.page;
            self.leave();
            tx.scroll_to_instant(format!("page/{}", leaving.label()), 0.0, 0.0);
        }
        self.history.clear();
        self.page = page;
        self.offset.set(0.0);
        self.arrived();
    }

    /// Open the WackChatter Stats destination for a validated `tokentrail://`
    /// link, at the top of the page or of the character's card it names.
    pub fn open_wackchatter_link(&mut self, link: WackChatterLink, tx: &mut Tx) {
        self.go(Page::WackChatter, tx);
        self.history.clear();
        self.offset.set(0.0);
        let range = self.wackchatter.range;
        self.wackchatter.card = link.character.clone().map(|id| CharacterUi::new(id, range));
        self.wackchatter.link = Some(link);
        tx.scroll_to_instant(scroll_key(self), 0.0, 0.0);
        self.arrived();
    }

    /// A view just came on screen by a link or the nav: it opens at its top,
    /// and its numbers count in now, or when they land (`poll`).
    fn arrived(&mut self) {
        self.counter = None;
        if self.has_figures() {
            self.arrive();
        }
    }

    /// Remember where the user is, for Back.
    fn push_here(&mut self) {
        let visit = Visit { place: self.place(), offset: self.offset.get() };
        if self.history.last() != Some(&visit) {
            self.history.push(visit);
        }
        if self.history.len() > HISTORY {
            self.history.remove(0);
        }
    }

    /// Open `model`'s card at the list's range, from anywhere in the app.
    pub fn open_card(&mut self, model: String) {
        self.open_card_at(model, self.models.range);
    }

    /// Open a model card at the range the page the user came from is showing.
    pub fn open_card_at(&mut self, model: String, range: Range) {
        if matches!(self.place(), Place::Model { model: ref m, .. } if *m == model) {
            return;
        }
        self.push_here();
        self.page = Page::Models;
        self.models.card = Some(CardUi::new(model, range));
        self.offset.set(0.0);
        self.arrived();
    }

    /// Open a family card at the range the user is already looking at, or
    /// the Families list's range when they come from elsewhere.
    pub fn open_family(&mut self, family: String) {
        if matches!(self.place(), Place::Family { family: ref f, .. } if *f == family) {
            return;
        }
        let range = match self.place() {
            Place::Model { range, .. } | Place::Project { range, .. } | Place::Family { range, .. } => range,
            Place::Page(_) | Place::Character { .. } => self.families.range,
        };
        self.push_here();
        self.page = Page::Families;
        self.families.card = Some(FamilyCardUi::new(family, range));
        self.offset.set(0.0);
        self.arrived();
    }

    /// Open `project`'s card at the list's range, from anywhere in the app.
    pub fn open_project(&mut self, project: String) {
        self.open_project_at(project, self.projects.range);
    }

    /// Open a project card at the range the page the user came from is showing.
    pub fn open_project_at(&mut self, project: String, range: Range) {
        if matches!(self.place(), Place::Project { project: ref p, .. } if *p == project) {
            return;
        }
        self.push_here();
        self.page = Page::Projects;
        self.projects.picking = None;
        self.projects.card = Some(ProjectCardUi::new(project, range));
        self.offset.set(0.0);
        self.arrived();
    }

    /// Open a character's card at the WackChatter page's range.
    pub fn open_character(&mut self, character: String) {
        if matches!(self.place(), Place::Character { character: ref c, .. } if *c == character) {
            return;
        }
        self.push_here();
        self.page = Page::WackChatter;
        self.wackchatter.hover_hour = None;
        self.wackchatter.card = Some(CharacterUi::new(character, self.wackchatter.range));
        self.offset.set(0.0);
        self.arrived();
    }

    /// Close the card on screen, if any, so its page shows its list next.
    fn leave(&mut self) {
        match self.page {
            Page::Models => self.models.card = None,
            Page::Projects => self.projects.card = None,
            Page::Families => self.families.card = None,
            Page::WackChatter => {
                self.wackchatter.card = None;
                self.wackchatter.hover_hour = None;
            }
            _ => {}
        }
    }

    /// Back where the user came from (Escape, the mouse's back button): the
    /// view they left, as they left it, counting nothing. With nowhere
    /// recorded, a card goes back to its list. Whether it went anywhere.
    pub fn back(&mut self, tx: &mut Tx) -> bool {
        let Some(visit) = self.history.pop() else {
            self.back_to_list(self.page, tx);
            return true;
        };
        self.leave();
        match visit.place {
            Place::Page(page) => {
                self.page = page;
                self.leave();
            }
            Place::Model { model, range } => {
                self.page = Page::Models;
                if self.models.card.as_ref().is_none_or(|c| c.model != model) {
                    self.models.card = Some(CardUi::new(model, range));
                }
            }
            Place::Project { project, range } => {
                self.page = Page::Projects;
                if self.projects.card.as_ref().is_none_or(|c| c.project != project) {
                    self.projects.card = Some(ProjectCardUi::new(project, range));
                }
            }
            Place::Family { family, range } => {
                self.page = Page::Families;
                if self.families.card.as_ref().is_none_or(|c| c.family != family) {
                    self.families.card = Some(FamilyCardUi::new(family, range));
                }
            }
            Place::Character { character, range } => {
                self.page = Page::WackChatter;
                if self.wackchatter.card.as_ref().is_none_or(|c| c.character != character) {
                    self.wackchatter.card = Some(CharacterUi::new(character, range));
                }
            }
        }
        self.offset.set(visit.offset);
        tx.scroll_to_instant(scroll_key(self), 0.0, visit.offset);
        self.counter = None;
        true
    }

    /// A page's list, as it was left when a link led away from it ("← all
    /// models"): scrolled to the same place, with its measure, search and
    /// filters untouched. Nothing counts. The back history starts over.
    pub fn back_to_list(&mut self, page: Page, tx: &mut Tx) {
        let offset = self.history.iter().rev().find(|v| v.place == Place::Page(page)).map_or(0.0, |v| v.offset);
        self.history.clear();
        self.page = page;
        self.leave();
        self.offset.set(offset);
        tx.scroll_to_instant(format!("page/{}", page.label()), 0.0, offset);
        self.counter = None;
    }

    /// Back to the Models list ("← all models").
    pub fn close_card(&mut self, tx: &mut Tx) {
        self.back_to_list(Page::Models, tx);
    }
}

impl CardUi {
    fn new(model: String, range: Range) -> Self {
        CardUi { model, range, running_total: false, rolling: false, hover: None, sort: ProjectSort::Tokens }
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

/// Take in a Families snapshot. As `land_models`: an identical one changes nothing.
pub fn land_families(s: &mut State, result: Result<FamiliesPage, String>) -> bool {
    let f = &mut s.families;
    match result {
        Ok(page) => {
            if f.page.as_deref() == Some(&page) {
                return false;
            }
            f.page = Some(Arc::new(page));
            f.error = None;
            true
        }
        Err(e) => {
            if f.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            f.error = Some(e);
            true
        }
    }
}

/// Take in a family-card snapshot, keeping a closed card's result for when it
/// opens again. Hover survives unless its day is gone.
pub fn land_family_card(s: &mut State, (family, range, result): FamilyCardResult) -> bool {
    let f = &mut s.families;
    let card = match result {
        Ok(card) => card,
        Err(e) => {
            if f.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            f.error = Some(e);
            return true;
        }
    };
    if let Some(snap) = &f.snap
        && snap.family == family
        && snap.range == range
        && snap.card.as_deref() == card.as_ref()
    {
        return false;
    }
    if let (Some(ui), Some(c)) = (f.card.as_mut(), card.as_ref())
        && (ui.hover.is_some_and(|h| h >= c.days.len()) || ui.range != range)
    {
        ui.hover = None;
    }
    let shown = f.card.as_ref().is_some_and(|ui| ui.family == family);
    f.snap = Some(FamilyCardSnap { family, range, card: card.map(Arc::new) });
    f.error = None;
    shown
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

/// Take in a Projects snapshot. As `land`: an identical one changes nothing,
/// and hover survives while its column is still there.
pub fn land_projects(s: &mut State, result: Result<ProjectsPage, String>) -> bool {
    let p = &mut s.projects;
    match result {
        Ok(page) => {
            if p.page.as_deref() == Some(&page) {
                return false;
            }
            if p.hover.is_some_and(|h| h >= page.columns().len()) || p.page.as_ref().is_some_and(|old| old.range != page.range) {
                p.hover = None;
            }
            p.page = Some(Arc::new(page));
            p.error = None;
            true
        }
        Err(e) => {
            if p.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            p.error = Some(e);
            true
        }
    }
}

/// Take in a Trends snapshot. As `land`: an identical one changes nothing;
/// what the pointer was over goes when the range changes or it is gone.
pub fn land_trends(s: &mut State, result: Result<TrendsPage, String>) -> bool {
    let t = &mut s.trends;
    match result {
        Ok(page) => {
            if t.page.as_deref() == Some(&page) {
                return false;
            }
            if t.page.as_ref().is_some_and(|old| old.range != page.range) {
                t.unhover();
            }
            if t.ridge.is_some_and(|j| j >= page.ridge.samples.len()) {
                t.ridge = None;
            }
            if t.bucket.is_some_and(|b| b >= page.buckets.len()) {
                t.bucket = None;
            }
            if t.seat.is_some_and(|(k, r)| page.seats.get(k).is_none_or(|seat| r >= seat.runs.len())) {
                t.seat = None;
            }
            t.page = Some(Arc::new(page));
            t.error = None;
            true
        }
        Err(e) => {
            if t.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            t.error = Some(e);
            true
        }
    }
}

/// Take in an Activity snapshot. As `land`: an identical one changes nothing;
/// peak hover survives while that peak is still there.
pub fn land_activity(s: &mut State, result: Result<ActivityPage, String>) -> bool {
    let a = &mut s.activity;
    match result {
        Ok(page) => {
            if a.page.as_deref() == Some(&page) {
                return false;
            }
            if a.peak.is_some_and(|i| i >= page.peaks_for(a.window).len()) {
                a.peak = None;
            }
            a.page = Some(Arc::new(page));
            a.error = None;
            true
        }
        Err(e) => {
            if a.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            a.error = Some(e);
            true
        }
    }
}

/// Take in a WackCode snapshot. As `land`: an identical one changes nothing.
/// A new range closes open chats; a same-range refresh keeps open rows that
/// are still present and reloads their timelines.
pub fn land_wackcode(s: &mut State, result: Result<WackCodePage, String>) -> bool {
    let w = &mut s.wackcode;
    match result {
        Ok(page) => {
            let previous = w.page.as_deref();
            if previous == Some(&page) {
                return false;
            }
            let first = previous.is_none();
            let range_changed = previous.is_some_and(|p| p.range != page.range);
            if range_changed {
                w.close_chats();
            } else if !first {
                w.reload_chats();
            }
            let known: HashSet<&str> = page.chat_rows.iter().map(|c| c.session_id.as_str()).collect();
            w.open.retain(|session| known.contains(session.as_str()));
            w.revealed.retain(|session| known.contains(session.as_str()));
            w.focus = w.focus.take().filter(|f| page.purposes.iter().any(|p| &p.name == f));
            w.hover = None;
            w.page = Some(Arc::new(page));
            w.error = None;
            true
        }
        Err(e) => {
            if w.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            w.error = Some(e);
            true
        }
    }
}

/// Take in a Compare snapshot. A pair that is no longer in the visible
/// catalog is cleared back to a chooser rather than silently replaced, and
/// the chooser stays up until a complete pair's board actually arrives.
pub fn land_compare(
    s: &mut State,
    (a, b, _range, _spend, result): CompareResult,
) -> bool {
    let c = &mut s.compare;
    let page = match result {
        Ok(page) => page,
        Err(e) => {
            if c.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            c.error = Some(e);
            return true;
        }
    };
    let mut changed = false;
    let known = |model: &str| page.catalog.iter().any(|m| m.model == model);
    if c.first.as_deref().is_some_and(|m| !known(m)) {
        c.first = None;
        c.choosing = Some(CompareSide::First);
        c.search_first = TextEdit::default();
        c.search_second = TextEdit::default();
        c.preview = None;
        changed = true;
    }
    if c.second.as_deref().is_some_and(|m| !known(m)) {
        c.second = None;
        c.choosing = Some(CompareSide::Second);
        c.search_first = TextEdit::default();
        c.search_second = TextEdit::default();
        c.preview = None;
        changed = true;
    }
    if (a.is_some() || b.is_some()) && (c.first.is_none() || c.second.is_none()) {
        c.choosing = Some(if c.first.is_none() { CompareSide::First } else { CompareSide::Second });
        changed = true;
    }
    let same = c.page.as_deref() == Some(&page);
    if !same {
        let old_key = c.page.as_ref().map(|p| {
            let pair = p.matchup.as_ref().map(|m| {
                (m.first.model.clone(), m.second.model.clone(), m.mileage.spend)
            });
            (p.range, pair)
        });
        let new_key = page.range;
        let new_pair = page.matchup.as_ref().map(|m| {
            (m.first.model.clone(), m.second.model.clone(), m.mileage.spend)
        });
        let data_moved = old_key != Some((new_key, new_pair));
        if data_moved || c.hover.is_some_and(|h| page.matchup.as_ref().is_none_or(|m| h >= m.race.columns.len())) {
            c.hover = None;
        }
        if data_moved {
            c.milestone_hover = None;
        }
        c.page = Some(Arc::new(page));
        changed = true;
    }
    if c.page.as_ref().is_some_and(|p| p.matchup.is_some()) {
        if c.choosing.is_some() || !same {
            c.choosing = None;
            c.search_first = TextEdit::default();
            c.search_second = TextEdit::default();
            c.preview = None;
        }
    } else if c.first.is_some() && c.second.is_some() && c.choosing.is_none() {
        c.choosing = Some(CompareSide::First);
    }
    if c.error.is_some() {
        c.error = None;
        changed = true;
    }
    changed
}

/// Take in a project card snapshot, as `land_card`.
pub fn land_project_card(s: &mut State, (project, range, result): (String, Range, Result<Option<ProjectCard>, String>)) -> bool {
    let p = &mut s.projects;
    let card = match result {
        Ok(card) => card,
        Err(e) => {
            if p.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            p.error = Some(e);
            return true;
        }
    };
    if let Some(snap) = &p.snap
        && snap.project == project
        && snap.range == range
        && snap.card.as_deref() == card.as_ref()
    {
        return false;
    }
    if let (Some(ui), Some(c)) = (p.card.as_mut(), card.as_ref())
        && (ui.hover.is_some_and(|h| h >= c.columns().len()) || ui.range != range)
    {
        ui.hover = None;
    }
    let shown = p.card.as_ref().is_some_and(|ui| ui.project == project);
    p.snap = Some(ProjectSnap { project, range, card: card.map(Arc::new) });
    p.error = None;
    shown
}

/// Take in the current-library snapshot. A new library identity clears the
/// old range view; a refresh of the same library keeps it until the range
/// refresh lands.
pub fn land_wackchatter_library(
    s: &mut State,
    stamp: u64,
    result: Result<WackChatterLibrary, String>,
) -> bool {
    let w = &mut s.wackchatter;
    match result {
        Ok(lib) => {
            if w.library_stamp == stamp && w.library.as_deref() == Some(&lib) {
                return false;
            }
            let new_id = lib.id.clone();
            let old_id = w.library.as_ref().map(|l| l.id.clone());
            if old_id.as_deref() != Some(new_id.as_str()) {
                w.range_snap = None;
                w.focus = None;
                w.hover_day = None;
                w.hover_bucket = None;
                w.hover_hour = None;
                w.all_cast = false;
                w.snap = None;
                w.portraits.clear();
                w.portrait_key = None;
            }
            if lib.state != WackLibraryState::Ready {
                w.range_snap = None;
            }
            w.library_stamp = stamp;
            w.library = Some(Arc::new(lib));
            w.error = None;
            true
        }
        Err(e) => {
            if w.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            w.error = Some(e);
            true
        }
    }
}

/// Take in a range snapshot. Results for an older library or range are
/// ignored; an identical snapshot keeps its Arc and the old view.
pub fn land_wackchatter_range(
    s: &mut State,
    range: Range,
    stamp: u64,
    result: Result<WackChatterRange, String>,
) -> bool {
    let w = &mut s.wackchatter;
    if w.library_stamp != stamp || w.range != range {
        return false;
    }
    if let Ok(snap) = &result
        && let Some(lib) = w.library.as_deref()
        && lib.state == WackLibraryState::Ready
        && lib.id != snap.library_id
    {
        return false;
    }
    match result {
        Ok(snap) => {
            let previous = w.range_snap.as_deref();
            if previous == Some(&snap) {
                return false;
            }
            let range_changed = previous.is_none_or(|p| p.range != snap.range);
            if range_changed {
                w.hover_day = None;
                w.hover_bucket = None;
                w.hover_hour = None;
            }
            w.focus = w.focus.take().filter(|f| snap.features.iter().any(|x| &x.name == f));
            w.range_snap = Some(Arc::new(snap));
            w.error = None;
            true
        }
        Err(e) => {
            if w.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            w.error = Some(e);
            true
        }
    }
}

/// Take in a character card. One read from an older library is ignored; an
/// identical one changes nothing; hover survives unless its column is gone.
pub fn land_character(s: &mut State, (character, range, stamp, result): CharacterResult) -> bool {
    let w = &mut s.wackchatter;
    if w.library_stamp != stamp {
        return false;
    }
    let card = match result {
        Ok(card) => card,
        Err(e) => {
            if w.error.as_deref() == Some(e.as_str()) {
                return false;
            }
            w.error = Some(e);
            return true;
        }
    };
    if w.snap.as_deref() == Some(&card) {
        return false;
    }
    if let Some(ui) = w.card.as_mut()
        && (ui.hover.is_some_and(|h| h >= card.columns().len()) || ui.range != range)
    {
        ui.hover = None;
    }
    let shown = w.card.as_ref().is_some_and(|ui| ui.character == character);
    w.snap = Some(Arc::new(card));
    w.error = None;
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

/// Request and land the call timelines of open WackCode chats. Only rows on
/// the visible page are asked for; a closed chat keeps whatever already
/// landed in its cache and drops an in-flight request.
fn poll_wackcode_calls(s: &mut State, store: &Arc<Store>, generation: u64) -> bool {
    if s.place() != Place::Page(Page::WackCode) {
        return false;
    }
    let Some(page) = s.wackcode.page.as_ref().map(Arc::clone) else {
        return false;
    };
    let sessions: Vec<String> = s
        .wackcode
        .open
        .iter()
        .filter(|session| page.chat_rows.iter().any(|c| c.session_id.as_str() == session.as_str()))
        .cloned()
        .collect();
    let mut done = Vec::new();
    for session in &sessions {
        if s.wackcode.calls.contains_key(session) {
            continue;
        }
        let key = (session.clone(), generation);
        let store = Arc::clone(store);
        let waker = s.shared.waker();
        let q = s.wackcode.timeline_queries.entry(session.clone()).or_insert_with(|| {
            let q = Latest::default();
            if let Some(w) = waker {
                q.set_waker(w);
            }
            q
        });
        q.request_if_changed(&key, move |(session, _)| {
            wackcode_calls(&store, &session).map_err(|e| e.to_string())
        });
        if let Some(result) = q.take() {
            done.push((session.clone(), result));
        }
    }
    let mut changed = false;
    for (session, result) in done {
        s.wackcode.timeline_queries.remove(&session);
        s.wackcode.calls.insert(session, result);
        changed = true;
    }
    changed
}

/// Settings' three snapshots, its message's clock, and what the service has
/// to say about a sync, an export or TokenTrail 1's history.
fn poll_settings(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    let shared = Arc::clone(&s.shared);
    let ui = &mut s.settings;
    let mut changed = ui.tick(t, tx);
    let first = (ui.names.is_none(), ui.folders.is_none(), ui.sources.is_none());
    if let Some((applied, result)) = ui.names_query.take() {
        changed |= ui.land_names(applied, result);
    }
    if let Some((applied, result)) = ui.folders_query.take() {
        changed |= ui.land_folders(applied, result);
    }
    if let Some(result) = ui.sources_query.take() {
        changed |= ui.land_sources(result);
    }
    let arrived = match ui.tab {
        Tab::Models => first.0 && ui.names.is_some(),
        Tab::Projects => first.1 && ui.folders.is_some(),
        Tab::Sources => first.2 && ui.sources.is_some(),
    };
    if arrived {
        tx.animated();
    }
    if let Some(asked) = ui.sync {
        let pass = shared.pass.lock().unwrap_or_else(|p| p.into_inner());
        if pass.answers >= asked {
            ui.sync = None;
            ui.synced = true;
            ui.pass = pass.clone();
            changed = true;
        }
    }
    if matches!(ui.export, Some(Export::Writing(_))) {
        let export = shared.export.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if export.is_some() && export != ui.export {
            ui.export = export;
            changed = true;
        }
    }
    if let Some(asked) = ui.bringing {
        let brought = shared.brought.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some((_, result)) = brought.filter(|(seq, _)| *seq >= asked) {
            ui.bringing = None;
            ui.brought = Some(result);
            changed = true;
        }
    }
    // Answered once it has been passed on and models.dev has spoken.
    let taken = ui.checking.is_some_and(|asked| shared.applied.load(Ordering::SeqCst) >= asked);
    let check = shared.prices.lock().unwrap_or_else(|p| p.into_inner());
    if ui.prices != *check || (taken && !check.asking) {
        ui.prices = check.clone();
        if taken && !check.asking {
            ui.checking = None;
        }
        changed |= ui.tab == Tab::Sources;
    }
    changed
}

/// Ask for what the WackChatter page shows: the library, then the range, then
/// the portraits both name.
fn request_wackchatter(s: &mut State, store: &Arc<Store>, generation: u64) {
    let stamp = s.shared.wackchatter_stamp.load(Ordering::SeqCst);
    let home = crate::service::home();
    s.wackchatter.library_query.request_if_changed(&stamp, move |stamp| {
        let result = wackchatter_library(&home).map_err(|e| e.to_string());
        (stamp, result)
    });
    if s.wackchatter.library_stamp == stamp
        && s.wackchatter.library.as_ref().is_some_and(|l| l.state == WackLibraryState::Ready)
    {
        let home = crate::service::home();
        let store = Arc::clone(store);
        let range = s.wackchatter.range;
        s.wackchatter.range_query.request_if_changed(
            &(range, generation, stamp),
            move |(range, _, stamp)| {
                let result = wackchatter_range(&store, &home, range).map_err(|e| e.to_string());
                (range, stamp, result)
            },
        );
    }
    if let Some(lib) = s.wackchatter.library.clone() {
        let missing: Vec<(String, u64)> = visible_portrait_keys(s)
            .into_iter()
            .filter(|(id, ver)| !s.wackchatter.portraits.contains_key(&(lib.id.clone(), id.clone(), *ver)))
            .collect();
        let key = (lib.id.clone(), missing.clone());
        if !missing.is_empty() && s.wackchatter.portrait_key.as_ref() != Some(&key) {
            s.wackchatter.portrait_key = Some(key.clone());
            let home = crate::service::home();
            s.wackchatter.portrait_query.request_if_changed(&key, move |(id, missing)| {
                let root = tt_core::wackchatter::current_library_path(&home);
                let mut out = Vec::new();
                if let Some(root) = root {
                    let ids: Vec<&str> = missing.iter().map(|(cid, _)| cid.as_str()).collect();
                    let images = tt_core::wackchatter::portraits_rgba(&root, &ids, 360, 540);
                    for ((cid, ver), image) in missing.iter().zip(images) {
                        if let Ok((w, h, rgba)) = image {
                            out.push((cid.clone(), *ver, w, h, rgba));
                        }
                    }
                }
                (id, missing, out)
            });
        }
    }
}

/// Ask for the open character's card, once the library it is read from is the
/// one on screen, and for their portrait at the card's size.
fn request_character(s: &mut State, store: &Arc<Store>, generation: u64, character: String, range: Range) {
    let stamp = s.shared.wackchatter_stamp.load(Ordering::SeqCst);
    let w = &mut s.wackchatter;
    if w.library_stamp != stamp || w.library.as_ref().is_none_or(|l| l.state != WackLibraryState::Ready) {
        return;
    }
    let (home, store) = (crate::service::home(), Arc::clone(store));
    w.card_query.request_if_changed(&(character, range, generation, stamp), move |(character, range, _, stamp)| {
        let result = character_card(&store, &home, &character, range);
        (character, range, stamp, result)
    });
    if let Some(key) = w.card_portrait_key().filter(|k| w.portrait.as_ref().is_none_or(|(have, _)| have != k)) {
        let home = crate::service::home();
        w.card_portrait_query.request_if_changed(&key, move |key| {
            let image = tt_core::wackchatter::current_library_path(&home).and_then(|root| {
                tt_core::wackchatter::portrait_rgba(&root, &key.1, PORTRAIT.0 * 2, PORTRAIT.1 * 2).ok()
            });
            (key, image)
        });
    }
}

/// Load the WackChatter page once, as soon as the app has its data, whatever
/// page is open. Its first load reads the whole chat library and decodes every
/// portrait, so one that waited for the click left the page blank. From then on
/// it refreshes on screen only, like every other page.
fn warm_wackchatter(s: &mut State, store: &Arc<Store>, generation: u64) {
    if s.wackchatter.warmed || s.shared.wackchatter_stamp.load(Ordering::SeqCst) == 0 {
        return;
    }
    let shown = s.page == Page::WackChatter;
    if !shown {
        request_wackchatter(s, store, generation);
    }
    let w = &mut s.wackchatter;
    w.warmed = w.error.is_some()
        || w.range_snap.is_some()
        || w.library.as_ref().is_some_and(|l| l.state != WackLibraryState::Ready);
    // Nobody saw this fail, so the first visit asks again.
    if !shown && w.error.take().is_some() {
        w.library_query.cancel();
        w.range_query.cancel();
    }
}

/// Runs at the start of every frame the app is woken for. Returns true only
/// when something on screen changed: an identical snapshot after a sync that
/// re-read the same files changes nothing and draws nothing.
pub fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    let mut changed = false;

    if let Some((seq, result)) = s
        .shared
        .open_result
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
        && seq == s.wackchatter.open_seq
    {
        s.wackchatter.notice = result.err();
        changed = true;
    }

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
    if let Some(result) = s.families.query.take() {
        let shown = s.page == Page::Families && s.families.card.is_none();
        let first = s.families.page.is_none();
        let answers = s.families.page.as_ref().map(|p| p.range) != Some(s.families.range);
        let from = if shown && !first { Some(s.figures()) } else { None };
        if land_families(s, result) {
            changed = true;
            settle_count(s, shown, first, answers, from);
            if answers {
                tx.animated();
            }
        }
    }
    if let Some((applied, result)) = s.projects.query.take() {
        let shown = s.place() == Place::Page(Page::Projects);
        let first = s.projects.page.is_none();
        let answers = s.projects.page.as_ref().map(|p| p.range) != Some(s.projects.range);
        let from = if shown && !first { Some(s.figures()) } else { None };
        if land_projects(s, result) {
            changed = true;
            settle_count(s, shown, first, answers, from);
            if answers {
                tx.animated();
            }
        }
        changed |= s.projects.settle_pending(applied);
    }
    if let Some((project, range, applied, result)) = s.projects.card_query.take() {
        let shown = s.page == Page::Projects && s.projects.card.as_ref().is_some_and(|ui| ui.project == project);
        let (first, answers) = match (s.projects.card.as_ref(), s.projects.snap.as_ref()) {
            (Some(ui), Some(snap)) if snap.project == ui.project && snap.card.is_some() => (false, snap.range != ui.range),
            _ => (true, true),
        };
        let from = if shown && !first { Some(s.figures()) } else { None };
        if land_project_card(s, (project, range, result)) {
            changed = true;
            settle_count(s, shown, first, answers, from);
            if answers {
                tx.animated();
            }
        }
        changed |= s.projects.settle_pending(applied);
    }
    if let Some(result) = s.trends.query.take() {
        let shown = s.place() == Place::Page(Page::Trends);
        let first = s.trends.page.is_none();
        let answers = s.trends.page.as_ref().map(|p| p.range) != Some(s.trends.range);
        let from = if shown && !first { Some(s.figures()) } else { None };
        if land_trends(s, result) {
            changed = true;
            settle_count(s, shown, first, answers, from);
            if answers {
                tx.animated();
            }
        }
    }
    if let Some(result) = s.activity.query.take() {
        let shown = s.place() == Place::Page(Page::Activity);
        let first = s.activity.page.is_none();
        let from = if shown && !first { Some(s.figures()) } else { None };
        if land_activity(s, result) {
            changed = true;
            settle_count(s, shown, first, false, from);
        }
    }
    if let Some(result) = s.wackcode.query.take() {
        let shown = s.place() == Place::Page(Page::WackCode);
        let first = s.wackcode.page.is_none();
        let answers = s.wackcode.page.as_ref().map(|p| p.range) != Some(s.wackcode.range);
        let from = if shown && !first { Some(s.figures()) } else { None };
        if land_wackcode(s, result) {
            changed = true;
            settle_count(s, shown, first, answers, from);
            if answers {
                tx.animated();
            }
        }
    }
    if let Some((stamp, result)) = s.wackchatter.library_query.take() {
        let shown = s.place() == Place::Page(Page::WackChatter);
        let had_range = s.wackchatter.range_snap.is_some();
        let from = if shown && had_range { Some(s.figures()) } else { None };
        if land_wackchatter_library(s, stamp, result) {
            // A card takes its name, colour and portrait from the library.
            changed |= s.page == Page::WackChatter;
            if shown && s.wackchatter.range_snap.is_some() && had_range {
                settle_count(s, true, false, false, from);
            }
        }
    }
    if let Some((range, stamp, result)) = s.wackchatter.range_query.take() {
        let current_stamp = s.shared.wackchatter_stamp.load(Ordering::SeqCst);
        if range == s.wackchatter.range && stamp == current_stamp {
            let shown = s.place() == Place::Page(Page::WackChatter);
            let first = s.wackchatter.range_snap.is_none();
            let answers = s.wackchatter.range_snap.as_ref().is_some_and(|p| p.range != range);
            let from = if shown && !first { Some(s.figures()) } else { None };
            if land_wackchatter_range(s, range, stamp, result) {
                changed |= shown;
                settle_count(s, shown, first, answers, from);
                if shown && (answers || first) {
                    tx.animated();
                }
            }
        }
    }
    if let Some((lib_id, requested, images)) = s.wackchatter.portrait_query.take() {
        let current = s.wackchatter.library.as_ref().map(|l| l.id.clone());
        if current.as_deref() == Some(lib_id.as_str()) {
            if !images.is_empty() {
                for (id, ver, w, h, rgba) in images {
                    s.wackchatter
                        .portraits
                        .insert((lib_id.clone(), id, ver), rune::Pixels::from_rgba(w, h, rgba));
                }
                changed |= s.page == Page::WackChatter;
            }
            let _ = requested;
        }
    }
    if let Some((key, image)) = s.wackchatter.card_portrait_query.take()
        && let Some((w, h, rgba)) = image
    {
        changed |= s.wackchatter.card_portrait_key().as_ref() == Some(&key);
        s.wackchatter.portrait = Some((key, rune::Pixels::from_rgba(w, h, rgba)));
    }
    if let Some(result) = s.wackchatter.card_query.take() {
        let shown = matches!(s.place(), Place::Character { ref character, .. } if *character == result.0);
        let (first, answers) = match s.wackchatter.card_page() {
            Some(card) => (false, card.range != result.1),
            None => (true, true),
        };
        let from = if shown && !first { Some(s.figures()) } else { None };
        if land_character(s, result) {
            changed = true;
            settle_count(s, shown, first, answers, from);
            if answers {
                tx.animated();
            }
        }
    }
    if let Some((a, b, range, spend, result)) = s.compare.query.take() {
        let key = s.compare.pair_key();
        let current = key.0.as_deref() == a.as_deref()
            && key.1.as_deref() == b.as_deref()
            && s.compare.range == range
            && s.compare.spend == spend;
        if current {
            let shown = s.place() == Place::Page(Page::Compare);
            let old = s.compare.page.as_ref().and_then(|p| p.matchup.as_ref());
            let first = old.is_none();
            let answers = old.is_some_and(|m| {
                let new = result.as_ref().ok().and_then(|p| p.matchup.as_ref());
                new.is_some_and(|n| {
                    n.first.model != m.first.model
                        || n.second.model != m.second.model
                        || n.mileage.spend != m.mileage.spend
                        || s.compare.page.as_ref().is_some_and(|p| p.range != range)
                })
            });
            let mut from = if shown && !first { Some(s.figures()) } else { None };
            if let (Some(f), Some(old_m), Ok(_), Some(new_m)) =
                (from.as_mut(), old, &result, result.as_ref().ok().and_then(|p| p.matchup.as_ref()))
            {
                let pair_changed = old_m.first.model != new_m.first.model
                    || old_m.second.model != new_m.second.model;
                if pair_changed {
                    // A new model counts from the figure that stood in its
                    // seat, so changing the matchup still answers in a sweep.
                    let flipped = s.compare.first.as_deref().is_some_and(|m| m != new_m.first.model);
                    let shown_m = new_m.oriented(flipped);
                    let old_tokens = [old_m.first.tokens as f64, old_m.second.tokens as f64];
                    let old_spend = [
                        old_m.mileage.first_tokens.unwrap_or(0.0),
                        old_m.mileage.second_tokens.unwrap_or(0.0),
                    ];
                    let old_wins = [old_m.race.first_wins as f64, old_m.race.second_wins as f64];
                    for (i, side) in [&shown_m.first, &shown_m.second].iter().enumerate() {
                        // A model that stayed keeps its own old figure.
                        if side.model == old_m.first.model || side.model == old_m.second.model {
                            continue;
                        }
                        f.insert(format!("compare/tokens/{}", side.model), old_tokens[i]);
                        f.insert(format!("compare/spend/{}", side.model), old_spend[i]);
                        f.insert(format!("compare/wins/{}", side.model), old_wins[i]);
                    }
                }
            }
            if land_compare(s, (a, b, range, spend, result)) {
                changed = true;
                let board = s.compare.page.as_ref().is_some_and(|p| p.matchup.is_some());
                if board {
                    settle_count(s, shown, first, answers, from);
                    if answers || first {
                        tx.animated();
                    }
                } else if shown {
                    s.counter = None;
                }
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

    if let Some(result) = s.families.card_query.take() {
        let shown = s.page == Page::Families && s.families.card.as_ref().is_some_and(|ui| ui.family == result.0);
        let (first, answers) = match (s.families.card.as_ref(), s.families.snap.as_ref()) {
            (Some(ui), Some(snap)) if snap.family == ui.family && snap.card.is_some() => (false, snap.range != ui.range),
            _ => (true, true),
        };
        let from = if shown && !first { Some(s.figures()) } else { None };
        if land_family_card(s, result) {
            changed = true;
            settle_count(s, shown, first, answers, from);
            if answers {
                tx.animated();
            }
        }
    }

    changed |= poll_settings(s, t, tx);

    s.swirl.step(!s.reduce_motion.get(), t, tx);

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
    // Only what is on screen is asked for, and WackChatter once ahead of it.
    if let Some(store) = s.shared.store.get() {
        let generation = s.shared.generation.load(Ordering::SeqCst);
        // Read after the generation: the service counts a command written
        // before it moves the generation, so a page asked for at this
        // generation shows every command counted here.
        let applied = s.shared.applied.load(Ordering::SeqCst);
        let store = Arc::clone(store);
        let timeline_store = Arc::clone(&store);
        match s.place() {
            Place::Page(Page::Overview) => s.overview_query.request_if_changed(&(s.range, generation), move |(range, _)| {
                overview_page(&store, range).map_err(|e| e.to_string())
            }),
            Place::Page(Page::Models) => {
                s.models.query.request_if_changed(&(s.models.range, generation), move |(range, _)| {
                    models_page(&store, range).map_err(|e| e.to_string())
                })
            }
            Place::Model { model, range } => {
                s.models.card_query.request_if_changed(&(model, range, generation), move |(model, range, _)| {
                    let result = model_card(&store, &model, range).map_err(|e| e.to_string());
                    (model, range, result)
                })
            }
            Place::Page(Page::Families) => {
                s.families.query.request_if_changed(&(s.families.range, generation), move |(range, _)| {
                    families_page(&store, range).map_err(|e| e.to_string())
                })
            }
            Place::Family { family, range } => {
                s.families.card_query.request_if_changed(&(family, range, generation), move |(family, range, _)| {
                    let result = family_card(&store, &family, range).map_err(|e| e.to_string());
                    (family, range, result)
                })
            }
            Place::Page(Page::Projects) => {
                s.projects.query.request_if_changed(&(s.projects.range, generation), move |(range, _)| {
                    (applied, projects_page(&store, range).map_err(|e| e.to_string()))
                })
            }
            Place::Project { project, range } => {
                s.projects.card_query.request_if_changed(&(project, range, generation), move |(project, range, _)| {
                    let result = project_card(&store, &project, range).map_err(|e| e.to_string());
                    (project, range, applied, result)
                })
            }
            Place::Page(Page::Trends) => s.trends.query.request_if_changed(&(s.trends.range, generation), move |(range, _)| {
                trends_page(&store, range).map_err(|e| e.to_string())
            }),
            Place::Page(Page::Activity) => s.activity.query.request_if_changed(&generation, move |_| {
                activity_page(&store).map_err(|e| e.to_string())
            }),
            Place::Page(Page::Compare) => {
                let (a, b) = s.compare.pair_key();
                let (range, spend) = (s.compare.range, s.compare.spend);
                s.compare.query.request_if_changed(
                    &(a.clone(), b.clone(), range, spend, generation),
                    move |(a, b, range, spend, _)| {
                        let result = compare_page(&store, a.as_deref(), b.as_deref(), range, spend)
                            .map_err(|e| e.to_string());
                        (a.clone(), b.clone(), range, spend, result)
                    },
                )
            }
            Place::Page(Page::WackCode) => s.wackcode.query.request_if_changed(
                &(s.wackcode.range, generation),
                move |(range, _)| wackcode_page(&store, range).map_err(|e| e.to_string()),
            ),
            Place::Page(Page::Settings) => {
                // Both lists: each tab's word counts the suggestions waiting.
                let names = Arc::clone(&store);
                s.settings.names_query.request_if_changed(&generation, move |_| {
                    (applied, names_page(&names).map_err(|e| e.to_string()))
                });
                let folders = Arc::clone(&store);
                s.settings.folders_query.request_if_changed(&generation, move |_| {
                    (applied, folders_page(&folders).map_err(|e| e.to_string()))
                });
                if s.settings.tab == Tab::Sources {
                    let home = crate::service::home();
                    s.settings.sources_query.request_if_changed(&generation, move |_| {
                        let tt1 = tt_core::tt1_import::find_tt1().is_some();
                        sources_page(&store, &home, tt1).map_err(|e| e.to_string())
                    });
                }
            }
            Place::Page(Page::WackChatter) => request_wackchatter(s, &store, generation),
            Place::Character { character, range } => {
                request_wackchatter(s, &store, generation);
                request_character(s, &store, generation, character, range);
            }
        }
        warm_wackchatter(s, &timeline_store, generation);
        if s.place() == Place::Page(Page::WackCode) {
            changed |= poll_wackcode_calls(s, &timeline_store, generation);
        }
    }

    changed
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn scratch() -> std::path::PathBuf {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("tokentrail-state-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn state_at(path: &std::path::Path) -> State {
        State::with_prefs(Arc::new(Shared::default()), rune::prefs::Prefs::at(path))
    }

    #[test]
    fn closing_saves_the_last_normal_window_size() {
        use crate::view_prefs::{load_window_size, WindowSize};

        let dir = scratch();
        let path = dir.join("prefs.json");
        {
            let mut s = state_at(&path);
            let normal = rune::WindowGeometry::from_parts((2600, 1400), 2.0, true, false, false);
            assert!(!s.note_window_geometry(normal), "geometry does not redraw the page");
            s.note_window_geometry(rune::WindowGeometry::from_parts((2880, 1800), 2.0, true, true, false));
            s.note_window_geometry(rune::WindowGeometry::from_parts((2880, 1800), 2.0, true, false, true));
            s.flush_prefs();
        }
        let saved = Some(WindowSize { width: 1300, height: 700 });
        assert_eq!(load_window_size(&rune::prefs::Prefs::at(&path)), saved);

        let mut s = state_at(&path);
        s.flush_prefs();
        drop(s);
        assert_eq!(load_window_size(&rune::prefs::Prefs::at(&path)), saved, "no report leaves the saved size alone");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn remembered_choices_are_in_place_before_the_first_query() {
        let dir = scratch();
        let path = dir.join("prefs.json");
        {
            let mut s = state_at(&path);
            s.set_range(Range::D7);
            s.set_models_range(Range::D30);
            s.set_measure(Measure::Cost);
            s.set_families_range(Range::D90);
            s.set_families_measure(Measure::Calls);
            s.set_projects_range(Range::D90);
            s.toggle_highlight_pinned();
            s.set_trends_range(Range::Y1);
            s.set_compare_range(Range::D30);
            s.set_peak_window(Range::Y1);
            s.set_wackcode_range(Range::D7);
            s.set_wackchatter_range(Range::D90);
        }

        let s = state_at(&path);
        assert_eq!(s.range, Range::D7);
        assert_eq!(s.models.range, Range::D30);
        assert_eq!(s.models.measure, Measure::Cost);
        assert_eq!(s.families.range, Range::D90);
        assert_eq!(s.families.measure, Measure::Calls);
        assert_eq!(s.projects.range, Range::D90);
        assert!(s.projects.highlight_pinned);
        assert_eq!(s.trends.range, Range::Y1);
        assert_eq!(s.compare.range, Range::D30);
        assert_eq!(s.activity.window, Range::Y1);
        assert_eq!(s.wackcode.range, Range::D7);
        assert_eq!(s.wackchatter.range, Range::D90);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_inherited_card_range_stays_local_until_the_user_changes_it() {
        let dir = scratch();
        let path = dir.join("prefs.json");
        {
            let mut s = state_at(&path);
            s.set_models_range(Range::D90);
            s.set_projects_range(Range::D90);
            s.set_families_range(Range::D90);
        }

        let mut s = state_at(&path);
        s.open_card_at("model".into(), Range::D7);
        s.open_project_at("project".into(), Range::D7);
        s.families.card = Some(FamilyCardUi::new("family".into(), Range::D7));
        drop(s);

        let s = state_at(&path);
        assert_eq!(s.models.range, Range::D90, "opening a card does not overwrite the models choice");
        assert_eq!(s.projects.range, Range::D90, "opening a card does not overwrite the projects choice");
        assert_eq!(s.families.range, Range::D90, "opening a card does not overwrite the families choice");

        let mut s = s;
        s.open_card_at("model".into(), Range::D7);
        s.open_project_at("project".into(), Range::D7);
        s.families.card = Some(FamilyCardUi::new("family".into(), Range::D7));
        s.set_model_card_range(Range::D30);
        s.set_project_card_range(Range::D30);
        s.set_family_card_range(Range::D30);
        assert_eq!(s.models.range, Range::D30);
        assert_eq!(s.projects.range, Range::D30);
        assert_eq!(s.families.range, Range::D30);
        drop(s);

        let s = state_at(&path);
        assert_eq!(s.models.range, Range::D30);
        assert_eq!(s.projects.range, Range::D30);
        assert_eq!(s.families.range, Range::D30);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn choosing_the_value_already_shown_does_not_rewrite_another_launches_change() {
        let dir = scratch();
        let path = dir.join("prefs.json");
        {
            let mut setup = state_at(&path);
            setup.set_projects_range(Range::D90);
        }
        let mut first = state_at(&path);
        {
            let mut second = state_at(&path);
            second.set_projects_range(Range::D7);
        }

        first.set_projects_range(Range::D90);
        drop(first);

        assert_eq!(state_at(&path).projects.range, Range::D7);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_save_still_applies_the_choice_for_this_run() {
        let dir = scratch();
        let blocker = dir.join("not-a-directory");
        std::fs::write(&blocker, b"x").unwrap();
        let mut s = state_at(&blocker.join("prefs.json"));
        s.set_projects_range(Range::D30);
        assert_eq!(s.projects.range, Range::D30);
        let _ = std::fs::remove_dir_all(dir);
    }
}
