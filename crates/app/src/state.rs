//! App state and the per-frame `poll` that brings background results in.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use rune::{Latest, Tx};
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
            overview_query: Latest::default(),
        }
    }

    pub fn set_waker(&mut self, waker: rune::Waker) {
        self.overview_query.set_waker(waker.clone());
        self.shared.set_waker(waker);
    }

    pub fn set_range(&mut self, range: Range) {
        if self.range != range {
            self.range = range;
            self.hover = None;
        }
    }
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
pub fn poll(s: &mut State, _t: f64, _tx: &mut Tx) -> bool {
    let mut changed = false;

    if let Some(result) = s.overview_query.take() {
        changed |= land(s, result);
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
    if let Some(store) = s.shared.store.get() {
        let key = (s.range, s.shared.generation.load(Ordering::SeqCst));
        let store = Arc::clone(store);
        s.overview_query
            .request_if_changed(&key, move |(range, _)| overview_page(&store, range).map_err(|e| e.to_string()));
    }

    changed
}
