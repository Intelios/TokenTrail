//! View choices the user expects to find again after a restart.
//!
//! These belong to the app, not to usage history: Rune keeps them in its own
//! preferences file, apart from SQLite and the sync service. Each control has
//! its own key and stable token so an obsolete value falls back to that
//! control's default without disturbing the others.

use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};

use rune::prefs::Prefs;
use tt_core::pages::activity::PEAK_WINDOWS;
use tt_core::pages::overview::Range;

use crate::state::{Measure, MODEL_RANGES, TREND_RANGES, WACKCHATTER_RANGES, WACKCODE_RANGES};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangePref {
    Overview,
    Models,
    Families,
    Projects,
    Trends,
    Compare,
    WackCode,
    WackChatter,
    PeakWindow,
}

impl RangePref {
    fn key(self) -> &'static str {
        match self {
            RangePref::Overview => "view.overview.range",
            RangePref::Models => "view.models.range",
            RangePref::Families => "view.families.range",
            RangePref::Projects => "view.projects.range",
            RangePref::Trends => "view.trends.range",
            RangePref::Compare => "view.compare.range",
            RangePref::WackCode => "view.wackcode.range",
            RangePref::WackChatter => "view.wackchatter.range",
            RangePref::PeakWindow => "view.activity.peak-window",
        }
    }

    fn offered(self) -> &'static [Range] {
        match self {
            RangePref::Overview => &Range::ALL,
            RangePref::Models | RangePref::Families | RangePref::Projects => &MODEL_RANGES,
            RangePref::Trends => &TREND_RANGES,
            RangePref::PeakWindow => &PEAK_WINDOWS,
            RangePref::Compare => &MODEL_RANGES,
            RangePref::WackCode => &WACKCODE_RANGES,
            RangePref::WackChatter => &WACKCHATTER_RANGES,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeasurePref {
    Models,
    Families,
}

impl MeasurePref {
    fn key(self) -> &'static str {
        match self {
            MeasurePref::Models => "view.models.measure",
            MeasurePref::Families => "view.families.measure",
        }
    }
}

/// The values read before the first frame.
pub struct Saved {
    overview_range: Range,
    models_range: Range,
    models_measure: Measure,
    families_range: Range,
    families_measure: Measure,
    projects_range: Range,
    highlight_pinned: bool,
    trends_range: Range,
    compare_range: Range,
    peak_window: Range,
    wackcode_range: Range,
    wackchatter_range: Range,
}

impl Saved {
    pub fn range(&self, pref: RangePref) -> Range {
        match pref {
            RangePref::Overview => self.overview_range,
            RangePref::Models => self.models_range,
            RangePref::Families => self.families_range,
            RangePref::Projects => self.projects_range,
            RangePref::Trends => self.trends_range,
            RangePref::Compare => self.compare_range,
            RangePref::WackCode => self.wackcode_range,
            RangePref::WackChatter => self.wackchatter_range,
            RangePref::PeakWindow => self.peak_window,
        }
    }

    pub fn measure(&self, pref: MeasurePref) -> Measure {
        match pref {
            MeasurePref::Models => self.models_measure,
            MeasurePref::Families => self.families_measure,
        }
    }

    pub fn highlight_pinned(&self) -> bool {
        self.highlight_pinned
    }
}

/// Saves explicit changes off the UI thread, in click order. Dropping the
/// handle closes the queue and waits for the last save, so a normal quit keeps
/// the last choice; a killed process may lose the newest one.
pub struct ViewPrefs {
    updates: Option<Sender<Update>>,
    writer: Option<JoinHandle<()>>,
}

enum Update {
    Range(RangePref, Range),
    Measure(MeasurePref, Measure),
    HighlightPinned(bool),
    Flush(Sender<()>),
}

impl ViewPrefs {
    pub fn load(prefs: &Prefs) -> Saved {
        Saved {
            overview_range: load_range(prefs, RangePref::Overview),
            models_range: load_range(prefs, RangePref::Models),
            models_measure: load_measure(prefs, MeasurePref::Models),
            families_range: load_range(prefs, RangePref::Families),
            families_measure: load_measure(prefs, MeasurePref::Families),
            projects_range: load_range(prefs, RangePref::Projects),
            highlight_pinned: prefs.get::<bool>("view.projects.highlight-pinned").unwrap_or(false),
            trends_range: load_range(prefs, RangePref::Trends),
            compare_range: load_range(prefs, RangePref::Compare),
            peak_window: load_range(prefs, RangePref::PeakWindow),
            wackcode_range: load_range(prefs, RangePref::WackCode),
            wackchatter_range: load_range(prefs, RangePref::WackChatter),
        }
    }

    pub fn start(prefs: Prefs) -> Self {
        let (tx, rx) = mpsc::channel();
        let writer = thread::Builder::new().name("tokentrail-view-prefs".into()).spawn(move || {
            let mut prefs = prefs;
            while let Ok(update) = rx.recv() {
                match update {
                    Update::Range(pref, range) => {
                        let _ = prefs.set(pref.key(), range_token(range));
                    }
                    Update::Measure(pref, measure) => {
                        let _ = prefs.set(pref.key(), measure_token(measure));
                    }
                    Update::HighlightPinned(on) => {
                        let _ = prefs.set("view.projects.highlight-pinned", &on);
                    }
                    Update::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
        match writer {
            Ok(writer) => ViewPrefs { updates: Some(tx), writer: Some(writer) },
            Err(_) => ViewPrefs { updates: None, writer: None },
        }
    }

    pub fn set_range(&mut self, pref: RangePref, range: Range) {
        if pref.offered().contains(&range) {
            self.send(Update::Range(pref, range));
        }
    }

    pub fn set_measure(&mut self, pref: MeasurePref, measure: Measure) {
        self.send(Update::Measure(pref, measure));
    }

    pub fn set_highlight_pinned(&mut self, on: bool) {
        self.send(Update::HighlightPinned(on));
    }

    /// Wait until every earlier save has finished. Called on close and quit,
    /// since Rune's normal exit skips destructors.
    pub fn flush(&self) {
        let Some(updates) = &self.updates else { return };
        let (done, waiting) = mpsc::channel();
        if updates.send(Update::Flush(done)).is_ok() {
            let _ = waiting.recv();
        }
    }

    fn send(&self, update: Update) {
        if let Some(updates) = &self.updates {
            let _ = updates.send(update);
        }
    }
}

impl Drop for ViewPrefs {
    fn drop(&mut self) {
        self.updates.take();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

fn load_range(prefs: &Prefs, pref: RangePref) -> Range {
    prefs
        .get::<String>(pref.key())
        .and_then(|token| range_from_token(&token))
        .filter(|range| pref.offered().contains(range))
        .unwrap_or(Range::All)
}

fn load_measure(prefs: &Prefs, pref: MeasurePref) -> Measure {
    prefs.get::<String>(pref.key()).and_then(|token| measure_from_token(&token)).unwrap_or(Measure::Tokens)
}

fn range_token(range: Range) -> &'static str {
    match range {
        Range::D7 => "7d",
        Range::D30 => "30d",
        Range::D90 => "90d",
        Range::Y1 => "1y",
        Range::All => "all",
    }
}

fn range_from_token(token: &str) -> Option<Range> {
    match token {
        "7d" => Some(Range::D7),
        "30d" => Some(Range::D30),
        "90d" => Some(Range::D90),
        "1y" => Some(Range::Y1),
        "all" => Some(Range::All),
        _ => None,
    }
}

fn measure_token(measure: Measure) -> &'static str {
    match measure {
        Measure::Tokens => "tokens",
        Measure::Cost => "cost",
        Measure::Calls => "calls",
    }
}

fn measure_from_token(token: &str) -> Option<Measure> {
    match token {
        "tokens" => Some(Measure::Tokens),
        "cost" => Some(Measure::Cost),
        "calls" => Some(Measure::Calls),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tokentrail-prefs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("prefs.json")
    }

    #[test]
    fn missing_values_keep_their_own_defaults() {
        let saved = ViewPrefs::load(&Prefs::memory());
        assert_eq!(saved.range(RangePref::Models), Range::All);
        assert_eq!(saved.measure(MeasurePref::Models), Measure::Tokens);
    }

    #[test]
    fn a_range_is_accepted_only_where_that_page_offers_it() {
        let mut raw = Prefs::memory();
        raw.set("view.models.range", "1y").unwrap();
        raw.set("view.models.measure", "tokens").unwrap();
        raw.set("view.families.range", "90d").unwrap();
        raw.set("view.trends.range", "1y").unwrap();
        raw.set("view.families.measure", "dollars").unwrap();
        raw.set("view.projects.highlight-pinned", "yes").unwrap();
        let saved = ViewPrefs::load(&raw);

        assert_eq!(saved.range(RangePref::Models), Range::All);
        assert_eq!(saved.range(RangePref::Trends), Range::Y1);
        assert_eq!(saved.range(RangePref::Families), Range::D90);
        assert_eq!(saved.measure(MeasurePref::Families), Measure::Tokens);
        assert!(!saved.highlight_pinned());
    }

    #[test]
    fn a_file_round_trip_restores_every_kind_of_choice() {
        let path = scratch("round-trip");
        let mut prefs = ViewPrefs::start(Prefs::at(&path));
        prefs.set_range(RangePref::Projects, Range::D90);
        prefs.set_measure(MeasurePref::Models, Measure::Calls);
        prefs.set_highlight_pinned(true);
        prefs.flush();
        let saved = ViewPrefs::load(&Prefs::at(&path));
        assert_eq!(saved.range(RangePref::Projects), Range::D90);
        assert_eq!(saved.measure(MeasurePref::Models), Measure::Calls);
        assert!(saved.highlight_pinned());
        drop(prefs);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_peak_window_has_its_own_offered_set() {
        let mut raw = Prefs::memory();
        raw.set("view.activity.peak-window", "7d").unwrap();
        assert_eq!(ViewPrefs::load(&raw).range(RangePref::PeakWindow), Range::All);
    }
}
