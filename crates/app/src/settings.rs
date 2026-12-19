//! What Settings is doing: which tab, what is open, ticked or being typed,
//! and every action its buttons take.
//!
//! A change shows in the click's own frame: the page works out the result
//! itself (`NamesPage::with`, `FoldersPage::with`), keeps it up while the
//! service writes, and takes the first snapshot asked for after the write
//! (`due`). The last change can be undone for a few seconds from a message.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rune::{Latest, TextEdit, Tx};
use tt_core::export::Format;
use tt_core::names::{NameChange, Suggestion};
use tt_core::pages::model_names::{NamesPage, day_date, local_day};
use tt_core::pages::project_folders::{FolderChange, FoldersPage, Offer, Why, ignore_rule};
use tt_core::pages::sources::SourcesPage;

use crate::format;
use crate::pages::projects::display_path;
use crate::service::{Change, Command};
use crate::state::State;

/// How long a message offers to undo what it says.
pub const TOAST_SECS: f64 = 7.0;

pub const FIND: &str = "settings/find";
pub const RENAME: &str = "settings/rename";
pub const NAMING: &str = "settings/naming";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Models,
    Projects,
    Sources,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Models, Tab::Projects, Tab::Sources];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Models => "model names",
            Tab::Projects => "projects",
            Tab::Sources => "sources",
        }
    }
}

/// Which rows a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Show {
    #[default]
    All,
    /// Hidden models.
    Hidden,
    /// Projects whose folder is no longer there.
    Gone,
    /// Ignore rules.
    Ignored,
}

impl Show {
    pub fn label(self) -> &'static str {
        match self {
            Show::All => "all",
            Show::Hidden => "hidden",
            Show::Gone => "folder gone",
            Show::Ignored => "ignored",
        }
    }
}

/// The column a list is ordered by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Order {
    #[default]
    Tokens,
    Name,
    Count,
    When,
}

/// What the right side shows when nothing is ticked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pane {
    #[default]
    Open,
    Offers,
}

/// A list on the left and what it has picked: models and projects each have one.
#[derive(Default)]
pub struct ListUi {
    pub show: Show,
    pub order: Order,
    pub search: TextEdit,
    /// What the right side is about, by name (models) or folder (projects).
    pub open: Option<String>,
    /// Ticked for a merge, in the order they were ticked.
    pub picks: Vec<String>,
    pub pane: Pane,
}

impl ListUi {
    pub fn merging(&self) -> bool {
        !self.picks.is_empty()
    }

    fn settle(&mut self, open: Option<String>) {
        self.picks.clear();
        self.pane = Pane::Open;
        if open.is_some() {
            self.open = open;
        }
    }
}

/// Splitting one raw name by date.
pub struct SplitUi {
    pub raw: String,
    /// The strip's day under the pointer, counted from its first.
    pub hover: Option<usize>,
    /// Whether the pointer is on a date already set.
    pub over_date: bool,
    /// A date being dragged: where it was, and where it is now.
    pub drag: Option<(i64, i64)>,
    /// A date just added, waiting for the name that starts there.
    pub naming: Option<(i64, TextEdit)>,
}

/// What the page showed before a change, to put back.
#[derive(Clone)]
enum Before {
    Names(Arc<NamesPage>),
    Folders(Arc<FoldersPage>),
}

pub struct Toast {
    pub text: String,
    /// The change, by command number, with the page before it.
    undo: (u64, Before),
    open: Option<String>,
    /// When it came up, on the window's clock; `poll` sets it.
    start: Option<f64>,
}

#[derive(Default)]
pub struct SettingsUi {
    pub tab: Tab,
    pub models: ListUi,
    pub projects: ListUi,
    pub names: Option<Arc<NamesPage>>,
    pub folders: Option<Arc<FoldersPage>>,
    pub sources: Option<Arc<SourcesPage>>,
    pub error: Option<String>,
    /// The command each page waits for: a snapshot asked for before it was
    /// written would put the old state back for a moment.
    names_due: u64,
    folders_due: u64,

    /// The name a merge will show, and what it was filled in as: untouched,
    /// it follows the ticks.
    pub into: TextEdit,
    filled: String,
    /// The project a merge goes into, when not the biggest.
    pub keep: Option<String>,
    pub rename: Option<TextEdit>,
    pub split: Option<SplitUi>,
    /// The raw name under the pointer, lit in the share bar.
    pub raw_hover: Option<usize>,
    /// Projects listing every folder that no longer exists.
    pub unfolded: HashSet<String>,
    pub rule: TextEdit,
    pub rule_open: Option<String>,
    pub toast: Option<Toast>,

    /// The `SyncNow` waiting for its pass, and whether one has been answered
    /// (what it found then shows beside each harness).
    pub sync: Option<u64>,
    pub synced: bool,
    pub pass: crate::service::Pass,
    pub export: Option<crate::service::Export>,
    pub format: Option<Format>,
    pub bringing: Option<u64>,
    pub brought: Option<Result<usize, String>>,
    /// The `CheckPrices` waiting for its answer, and how asking models.dev is
    /// going, whoever asked.
    pub checking: Option<u64>,
    pub prices: crate::service::PriceCheck,

    pub(crate) names_query: Latest<(u64, Result<NamesPage, String>)>,
    pub(crate) folders_query: Latest<(u64, Result<FoldersPage, String>)>,
    pub(crate) sources_query: Latest<Result<SourcesPage, String>>,
}

impl SettingsUi {
    pub fn list(&self) -> &ListUi {
        if self.tab == Tab::Projects { &self.projects } else { &self.models }
    }

    pub fn list_mut(&mut self) -> &mut ListUi {
        if self.tab == Tab::Projects { &mut self.projects } else { &mut self.models }
    }

    /// How many suggestions wait under a tab.
    pub fn waiting(&self, tab: Tab) -> usize {
        match tab {
            Tab::Models => self.names.as_ref().map_or(0, |p| p.suggestions.len()),
            Tab::Projects => self.folders.as_ref().map_or(0, |p| p.offers.len()),
            Tab::Sources => 0,
        }
    }

    /// The open model: the one picked, else the biggest in view.
    pub fn open_model(&self) -> Option<&tt_core::pages::model_names::ShownModel> {
        let page = self.names.as_deref()?;
        let hidden = self.models.show == Show::Hidden;
        self.models
            .open
            .as_deref()
            .and_then(|name| page.model(name))
            .or_else(|| page.models.iter().find(|m| m.hidden == hidden))
            .or_else(|| page.models.first())
    }

    pub fn open_project(&self) -> Option<&tt_core::pages::project_folders::Project> {
        let page = self.folders.as_deref()?;
        let gone = self.projects.show == Show::Gone;
        self.projects
            .open
            .as_deref()
            .and_then(|p| page.project(p))
            .or_else(|| page.projects.iter().find(|p| !gone || !p.exists))
            .or_else(|| page.projects.first())
    }

    /// The ignore rule whose folders are shown: the one picked, else the first.
    pub fn open_rule(&self) -> Option<usize> {
        let page = self.folders.as_deref()?;
        let picked = self.rule_open.as_ref().and_then(|r| page.rules.iter().position(|x| x == r));
        picked.or_else(|| (!page.rules.is_empty()).then_some(0))
    }

    /// The project a merge keeps: the one chosen, else the biggest ticked.
    pub fn kept(&self) -> Option<&str> {
        let page = self.folders.as_deref()?;
        let picks = &self.projects.picks;
        if let Some(keep) = self.keep.as_ref().filter(|k| picks.contains(k)) {
            return Some(keep);
        }
        page.projects.iter().map(|p| p.project.as_str()).find(|p| picks.iter().any(|x| x == p))
    }

    /// The biggest ticked model, whose name a merge starts from.
    fn biggest(&self) -> Option<String> {
        let page = self.names.as_deref()?;
        page.models.iter().map(|m| &m.name).find(|n| self.models.picks.contains(n)).cloned()
    }

    /// Fill the merge's name in from the ticks, unless it was typed over.
    fn refill(&mut self) {
        let name = self.biggest().unwrap_or_default();
        if self.into.text == self.filled || !self.models.merging() {
            self.into = TextEdit::new(name.clone());
            self.filled = name;
        }
    }

    /// Show every ticked model as `name`.
    pub fn choose_name(&mut self, name: &str) {
        self.into = TextEdit::new(name);
        // Choosing the biggest goes back to following the ticks.
        self.filled = self.biggest().unwrap_or_default();
    }

    /// Take a snapshot of model names, unless a change it doesn't have yet is
    /// on screen. Whether anything changed.
    pub fn land_names(&mut self, applied: u64, result: Result<NamesPage, String>) -> bool {
        if applied < self.names_due {
            return false;
        }
        match result {
            Ok(page) => {
                self.error = None;
                if self.names.as_deref() == Some(&page) {
                    return false;
                }
                self.models.picks.retain(|p| page.model(p).is_some_and(|m| !m.hidden));
                self.names = Some(Arc::new(page));
                self.refill();
                true
            }
            Err(e) => self.fail(e),
        }
    }

    pub fn land_folders(&mut self, applied: u64, result: Result<FoldersPage, String>) -> bool {
        if applied < self.folders_due {
            return false;
        }
        match result {
            Ok(page) => {
                self.error = None;
                if self.folders.as_deref() == Some(&page) {
                    return false;
                }
                self.projects.picks.retain(|p| page.project(p).is_some());
                self.folders = Some(Arc::new(page));
                true
            }
            Err(e) => self.fail(e),
        }
    }

    pub fn land_sources(&mut self, result: Result<SourcesPage, String>) -> bool {
        match result {
            Ok(page) => {
                if self.sources.as_deref() == Some(&page) {
                    return false;
                }
                self.sources = Some(Arc::new(page));
                self.error = None;
                true
            }
            Err(e) => self.fail(e),
        }
    }

    fn fail(&mut self, e: String) -> bool {
        if self.error.as_deref() == Some(e.as_str()) {
            return false;
        }
        self.error = Some(e);
        true
    }

    /// Let the message go once its time is up. Whether it went.
    pub fn tick(&mut self, t: f64, tx: &mut Tx) -> bool {
        let Some(toast) = self.toast.as_mut() else { return false };
        let end = *toast.start.get_or_insert(t) + TOAST_SECS;
        if t >= end - 1e-9 {
            self.toast = None;
            return true;
        }
        tx.wake_at(end);
        false
    }
}

/// "19 dec" for a moment, by the user's calendar.
pub fn date(ms: i64) -> String {
    format::short_date(&day_date(local_day(ms)))
}

/// The row `name` has in the list of `tab`.
pub fn row_key(tab: Tab, name: &str) -> String {
    format!("settings/{}/row/{name}", if tab == Tab::Projects { "projects" } else { "models" })
}

pub fn list_key(tab: Tab) -> &'static str {
    if tab == Tab::Projects { "settings/projects/list" } else { "settings/models/list" }
}

impl State {
    /// Show the list's row for what is open now.
    fn reveal_open(&mut self, tx: &mut Tx) {
        let tab = self.settings.tab;
        if let Some(open) = self.settings.list().open.clone() {
            tx.scroll_into_view_in(list_key(tab), row_key(tab, &open));
        }
    }

    pub fn settings_tab(&mut self, tab: Tab) {
        let ui = &mut self.settings;
        ui.tab = tab;
        ui.rename = None;
        ui.split = None;
        ui.toast = None;
        let list = ui.list_mut();
        list.search = TextEdit::default();
        list.settle(None);
    }

    pub fn settings_show(&mut self, show: Show) {
        let ui = &mut self.settings;
        ui.rename = None;
        ui.split = None;
        let list = ui.list_mut();
        list.show = show;
        list.search = TextEdit::default();
        list.settle(None);
        list.open = None;
    }

    /// A press on a row: it opens, or, while a merge is being put together,
    /// joins it.
    pub fn settings_row(&mut self, name: &str, can_tick: bool) {
        if self.settings.list().merging() && can_tick {
            return self.settings_tick(name);
        }
        let ui = &mut self.settings;
        if ui.list().show == Show::Ignored {
            ui.rule_open = Some(name.to_string());
            return;
        }
        ui.rename = None;
        ui.split = None;
        ui.raw_hover = None;
        ui.list_mut().settle(Some(name.to_string()));
    }

    pub fn settings_tick(&mut self, name: &str) {
        let ui = &mut self.settings;
        ui.rename = None;
        ui.split = None;
        let picks = &mut ui.list_mut().picks;
        match picks.iter().position(|p| p == name) {
            Some(i) => {
                picks.remove(i);
                if ui.into.text == name {
                    ui.filled = name.to_string();
                }
            }
            None => picks.push(name.to_string()),
        }
        ui.refill();
    }

    /// "merge with…": the open item is ticked and the search is ready for the
    /// others.
    pub fn settings_merge_with(&mut self, name: &str, tx: &mut Tx) {
        let ui = &mut self.settings;
        ui.keep = None;
        ui.list_mut().picks = vec![name.to_string()];
        ui.into = TextEdit::default();
        ui.filled = String::new();
        ui.refill();
        tx.focus(FIND, false);
    }

    pub fn settings_offers(&mut self) {
        let ui = &mut self.settings;
        ui.rename = None;
        ui.split = None;
        ui.list_mut().settle(None);
        ui.list_mut().pane = Pane::Offers;
    }

    /// Escape steps out of whatever is being done, then clears the search.
    pub fn settings_escape(&mut self) {
        let ui = &mut self.settings;
        if let Some(split) = ui.split.as_mut() {
            if split.naming.take().is_none() {
                ui.split = None;
            }
        } else if ui.rename.take().is_some() {
        } else if ui.list().merging() || ui.list().pane == Pane::Offers {
            ui.list_mut().settle(None);
        } else {
            ui.list_mut().search = TextEdit::default();
        }
    }

    // ── model names ─────────────────────────────────────────────────────

    /// Make a change, show it, and say so. Whether it could be made.
    fn change_names(&mut self, change: NameChange, says: String) -> bool {
        let ui = &mut self.settings;
        let Some(page) = ui.names.clone() else { return false };
        let Ok(next) = page.with(&change) else { return false };
        ui.names_due = self.shared.send(Command::Change(Change::Names(change)));
        ui.names = Some(Arc::new(next));
        ui.toast =
            Some(Toast { text: says, undo: (ui.names_due, Before::Names(page)), open: ui.models.open.clone(), start: None });
        true
    }

    pub fn merge_models(&mut self, tx: &mut Tx) {
        let ui = &self.settings;
        let (picks, into) = (ui.models.picks.clone(), ui.into.text.trim().to_string());
        if picks.len() < 2 || into.is_empty() {
            return;
        }
        let says = format!("{} models merged into {into}", picks.len());
        if self.change_names(NameChange::Merge { names: picks, into: into.clone() }, says) {
            let list = &mut self.settings.models;
            list.show = Show::All;
            list.search = TextEdit::default();
            list.settle(Some(into));
            tx.blur();
            self.reveal_open(tx);
        }
    }

    pub fn start_rename(&mut self, name: &str, tx: &mut Tx) {
        let mut edit = TextEdit::new(name);
        edit.set_selection(0, name.len());
        self.settings.rename = Some(edit);
        self.settings.split = None;
        tx.focus_when_shown(RENAME, false);
    }

    pub fn save_rename(&mut self, tx: &mut Tx) {
        let Some(edit) = self.settings.rename.take() else { return };
        let Some(from) = self.settings.open_model().map(|m| m.name.clone()) else { return };
        let into = edit.text.trim().to_string();
        if into.is_empty() || into == from {
            return;
        }
        let says = format!("{from} is now {into}");
        if self.change_names(NameChange::Merge { names: vec![from], into: into.clone() }, says) {
            self.settings.models.open = Some(into);
            self.reveal_open(tx);
        }
    }

    pub fn hide_model(&mut self, name: &str) {
        let says = format!("{name} hidden everywhere");
        if self.change_names(NameChange::Hide { name: name.into() }, says) {
            self.settings.models.open = None;
        }
    }

    pub fn unhide_model(&mut self, name: &str, tx: &mut Tx) {
        if self.change_names(NameChange::Unhide { name: name.into() }, format!("{name} is back")) {
            self.settings.models.show = Show::All;
            self.settings.models.open = Some(name.into());
            self.reveal_open(tx);
        }
    }

    pub fn separate_raw(&mut self, raw: &str) {
        self.settings.raw_hover = None;
        self.change_names(NameChange::Separate { raw: raw.into() }, format!("{raw} is its own model again"));
    }

    pub fn answer_names(&mut self, items: Vec<Suggestion>, yes: bool, tx: &mut Tx) {
        let Some(first) = items.first().cloned() else { return };
        let says = match (&first.into, yes) {
            _ if items.len() > 1 => format!("{} suggestions accepted", items.len()),
            (_, false) => format!("{} kept as its own model", first.name),
            (Some(into), true) => format!("{} merged into {into}", first.name),
            (None, true) => format!("{} hidden", first.name),
        };
        if self.change_names(NameChange::Answer { items, yes }, says) && self.settings.waiting(Tab::Models) == 0 {
            self.settings.models.settle(first.into.filter(|_| yes));
            self.reveal_open(tx);
        }
    }

    // ── splitting by date ───────────────────────────────────────────────

    pub fn start_split(&mut self, raw: &str) {
        self.settings.rename = None;
        self.settings.raw_hover = None;
        self.settings.split = Some(SplitUi { raw: raw.into(), hover: None, over_date: false, drag: None, naming: None });
    }

    /// Add a date at `at`: it waits for its name before anything is written.
    pub fn add_date(&mut self, at: i64, tx: &mut Tx) {
        if let Some(split) = self.settings.split.as_mut() {
            split.naming = Some((at, TextEdit::default()));
            split.hover = None;
            tx.focus_when_shown(NAMING, false);
        }
    }

    pub fn name_date(&mut self) {
        let Some(split) = self.settings.split.as_mut() else { return };
        let Some((at, edit)) = split.naming.take() else { return };
        let (raw, name) = (split.raw.clone(), edit.text.trim().to_string());
        if name.is_empty() {
            return;
        }
        let says = format!("{raw} is {name} from {}", date(at));
        self.change_names(NameChange::Split { raw, at, name }, says);
        self.follow_split();
    }

    pub fn move_date(&mut self, at: i64, to: i64) {
        let Some(raw) = self.settings.split.as_ref().map(|s| s.raw.clone()) else { return };
        if at != to {
            self.change_names(NameChange::MoveSplit { raw, at, to }, format!("the split is at {} now", date(to)));
            self.follow_split();
        }
    }

    pub fn drop_date(&mut self, at: i64) {
        let Some(raw) = self.settings.split.as_ref().map(|s| s.raw.clone()) else { return };
        self.change_names(NameChange::Unsplit { raw, at }, format!("split at {} removed", date(at)));
        self.follow_split();
    }

    /// Keep the model open that the split name still shows under, once its
    /// last stretch here is gone.
    fn follow_split(&mut self) {
        let ui = &mut self.settings;
        let (Some(page), Some(split)) = (ui.names.as_deref(), ui.split.as_ref()) else { return };
        let here = |m: &&tt_core::pages::model_names::ShownModel| m.raws.iter().any(|r| r.raw == split.raw);
        if ui.models.open.as_deref().and_then(|o| page.model(o)).filter(here).is_none() {
            ui.models.open = page.models.iter().find(here).map(|m| m.name.clone());
        }
    }

    // ── projects ────────────────────────────────────────────────────────

    fn change_folders(&mut self, change: FolderChange, says: String) -> bool {
        let ui = &mut self.settings;
        let Some(page) = ui.folders.clone() else { return false };
        let Ok(next) = page.with(&change) else { return false };
        ui.folders_due = self.shared.send(Command::Change(Change::Folders(change)));
        ui.folders = Some(Arc::new(next));
        ui.toast =
            Some(Toast { text: says, undo: (ui.folders_due, Before::Folders(page)), open: ui.projects.open.clone(), start: None });
        true
    }

    fn project_name(&self, project: &str) -> String {
        let page = self.settings.folders.as_deref();
        page.and_then(|p| p.project(project)).map_or_else(|| display_path(project), |p| p.name.clone())
    }

    pub fn merge_projects(&mut self, tx: &mut Tx) {
        let picks = self.settings.projects.picks.clone();
        let Some(into) = self.settings.kept().map(String::from) else { return };
        if picks.len() < 2 {
            return;
        }
        let says = format!("{} projects merged into {}", picks.len(), self.project_name(&into));
        if self.change_folders(FolderChange::Merge { projects: picks, into: into.clone() }, says) {
            self.settings.keep = None;
            let list = &mut self.settings.projects;
            list.show = Show::All;
            list.search = TextEdit::default();
            list.settle(Some(into));
            tx.blur();
            self.reveal_open(tx);
        }
    }

    pub fn separate_folder(&mut self, folder: &str) {
        self.change_folders(FolderChange::Separate { folder: folder.into() }, format!("{} is its own project", display_path(folder)));
    }

    pub fn regroup_project(&mut self, project: &str) {
        let says = format!("{} groups on its own again", self.project_name(project));
        self.change_folders(FolderChange::Regroup { project: project.into() }, says);
    }

    pub fn color_project(&mut self, project: &str, pin: Option<(u32, &str)>) {
        let name = self.project_name(project);
        let says = match pin {
            Some((_, color)) => format!("{name} is {color}"),
            None => format!("{name} picks its own colour"),
        };
        let color = pin.map(|(rgb, _)| format!("#{rgb:06x}"));
        self.change_folders(FolderChange::Pin { project: project.into(), color }, says);
    }

    pub fn ignore_folder(&mut self) {
        let Ok(rule) = ignore_rule(&self.settings.rule.text) else { return };
        let folder = self.settings.rule.text.trim().to_string();
        if self.change_folders(FolderChange::Ignore { folder }, format!("{rule} ignored")) {
            self.settings.rule = TextEdit::default();
            self.settings.rule_open = Some(rule);
        }
    }

    pub fn stop_ignoring(&mut self, rule: &str) {
        self.change_folders(FolderChange::Unignore { rule: rule.into() }, format!("{rule} counts again"));
    }

    pub fn answer_folder(&mut self, offer: Offer, yes: bool, tx: &mut Tx) {
        let (from, to) = (display_path(&offer.from), self.project_name(&offer.to));
        let says = match (offer.why, yes) {
            (Why::Moved, true) => format!("{to} keeps both folders together"),
            (Why::Moved, false) => format!("{from} is its own project"),
            (_, true) => format!("{from} merged into {to}"),
            (_, false) => format!("{from} kept as its own project"),
        };
        let into = offer.to.clone();
        if self.change_folders(FolderChange::Answer { offer, yes }, says) && self.settings.waiting(Tab::Projects) == 0 {
            self.settings.projects.settle(Some(into));
            self.reveal_open(tx);
        }
    }

    // ── both ────────────────────────────────────────────────────────────

    /// Take the last change back: the page as it was, at once, and the same
    /// in the store.
    pub fn undo_settings(&mut self, tx: &mut Tx) {
        let Some(toast) = self.settings.toast.take() else { return };
        let (change, before) = toast.undo;
        let seq = self.shared.send(Command::Undo(change));
        let ui = &mut self.settings;
        match before {
            Before::Names(page) => {
                ui.names = Some(page);
                ui.names_due = seq;
                ui.models.open = toast.open;
                ui.rename = None;
            }
            Before::Folders(page) => {
                ui.folders = Some(page);
                ui.folders_due = seq;
                ui.projects.open = toast.open;
            }
        }
        self.reveal_open(tx);
    }

    // ── sources ─────────────────────────────────────────────────────────

    pub fn sync_now(&mut self) {
        if self.settings.sync.is_none() {
            self.settings.sync = Some(self.shared.send(Command::SyncNow));
        }
    }

    pub fn export_calls(&mut self, format: Format) {
        if !matches!(self.settings.export, Some(crate::service::Export::Writing(_))) {
            self.settings.export = Some(crate::service::Export::Writing(0));
            self.settings.format = Some(format);
            // Or the last export's answer would be taken for this one's.
            *self.shared.export.lock().unwrap_or_else(|p| p.into_inner()) = None;
            self.shared.send(Command::Export(format));
        }
    }

    pub fn bring_over(&mut self) {
        if self.settings.bringing.is_none() {
            self.settings.bringing = Some(self.shared.send(Command::BringOverTt1));
            self.settings.brought = None;
        }
    }

    pub fn check_prices(&mut self) {
        if self.settings.checking.is_none() && !self.settings.prices.asking {
            self.settings.checking = Some(self.shared.send(Command::CheckPrices));
        }
    }

    /// Keep prices up to date from models.dev, or ask it only when told to.
    pub fn toggle_keep_prices(&mut self) {
        let on = !self.shared.keep_prices.fetch_xor(true, Ordering::SeqCst);
        self.remembered.set_keep_prices(on);
    }
}
