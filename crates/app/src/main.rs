//! TokenTrail 2: every AI token you burn while coding, in one native window.

#![forbid(unsafe_code)]

mod fixture;
mod format;
mod pages;
mod service;
mod shell;
mod state;
mod theme;
mod widgets;

use std::sync::Arc;

use rune::{AppSpec, Cx, El, ScrollSpec, col, text};
use tt_core::pages::overview::Range;

use crate::service::{Options, Shared};
use crate::state::{Page, State};

static FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/Geist-ExtraLight.ttf"),
    include_bytes!("../assets/fonts/Geist-Light.ttf"),
    include_bytes!("../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Regular.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Medium.ttf"),
];

/// Rune's headless tooling flags: those runs draw fixtures, never real data.
const HEADLESS_FLAGS: &[&str] =
    &["--snap", "--tree", "--script", "--list-scenes", "--strip", "--video", "--trace", "--html", "--list-windows"];

fn main() {
    rune::prewarm_gpu();
    let args: Vec<String> = std::env::args().collect();
    let headless = args.iter().any(|a| HEADLESS_FLAGS.contains(&a.as_str()));
    let shared = Arc::new(Shared::default());
    if !headless {
        let merge_tt1 = args.iter().any(|a| a == "--merge-tt1") || std::env::var_os("TT_MERGE_TT1").is_some();
        let db = std::env::var_os("TOKENTRAIL_DB").map(std::path::PathBuf::from);
        service::start(Arc::clone(&shared), Options { dev: cfg!(debug_assertions), db, merge_tt1 });
    }

    let mut spec = AppSpec::without_init("TokenTrail", (1240.0, 820.0), view);
    spec.min_size = Some((940.0, 640.0));
    spec.fonts = FONTS;
    spec.families = ("Geist", "Geist Mono");
    spec.scenes = SCENES;
    spec.setup = Some(|s: &mut State, waker| s.set_waker(waker));
    spec.poll = Some(state::poll);
    spec.with_init(move || State::new(shared)).run();
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let body = match s.page {
        Page::Overview => pages::overview::view(s, cx),
        other => unbuilt(other),
    };
    let scroller = col()
        .key(format!("page/{}", s.page.label()))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(body);
    shell::view(s, cx, scroller)
}

/// Sections not rebuilt yet: an empty void page.
fn unbuilt(page: Page) -> El {
    col()
        .w_full()
        .px(theme::GUTTER)
        .pt(60.0)
        .child(text(format!("{} · not rebuilt yet", page.label())).font(theme::BODY).color(theme::dim()))
}

type Scene = (&'static str, fn(&mut State));

/// Scenes show a finished sync at a fixed time, like a running app.
fn synced(s: &mut State) {
    s.status = service::Status::Ready;
    s.synced_at = 1_797_516_120_000;
}

const SCENES: &[Scene] = &[
    ("overview", |s| {
        synced(s);
        s.overview = Some(Arc::new(fixture::overview(Range::All)));
    }),
    ("hover", |s| {
        synced(s);
        s.overview = Some(Arc::new(fixture::overview(Range::All)));
        s.hover = Some(118);
    }),
    ("hover-left", |s| {
        synced(s);
        s.overview = Some(Arc::new(fixture::overview(Range::All)));
        s.hover = Some(30);
    }),
    ("range-30d", |s| {
        synced(s);
        s.range = Range::D30;
        s.overview = Some(Arc::new(fixture::overview(Range::D30)));
    }),
    ("importing", |s| s.status = service::Status::Importing),
    ("upgrading", |s| s.status = service::Status::Upgrading),
    ("models", |s| {
        synced(s);
        s.page = Page::Models;
        s.overview = Some(Arc::new(fixture::overview(Range::All)));
    }),
    // The development database, read headlessly: real history, no window.
    ("live", |s| {
        synced(s);
        s.overview = fixture::live(Range::All).map(Arc::new);
    }),
];

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn runtime() -> Runtime<State> {
        let mut s = State::new(Arc::new(Shared::default()));
        s.overview = Some(Arc::new(fixture::overview(Range::All)));
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(s, view, (1240.0, 820.0), env);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn a_sync_never_disturbs_what_you_are_looking_at() {
        let mut rt = runtime();
        let (x, y) = rt.find("chart/hover").expect("the chart's pointer layer");
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
        let hovered = rt.state.hover;
        assert!(hovered.is_some(), "the pointer picks a day");
        assert!(rt.find("chart/tip").is_some(), "and the tooltip opens");

        // A sync that re-read the same files lands an identical snapshot: the
        // old one stays (same allocation), nothing changes, hover stays.
        let before = Arc::clone(rt.state.overview.as_ref().unwrap());
        assert!(!state::land(&mut rt.state, Ok(fixture::overview(Range::All))));
        assert!(Arc::ptr_eq(&before, rt.state.overview.as_ref().unwrap()));
        assert_eq!(rt.state.hover, hovered);

        // A sync with new usage swaps the numbers under the open tooltip.
        let mut more = fixture::overview(Range::All);
        more.total_tokens += 1_000;
        more.days.last_mut().unwrap().total += 1_000;
        assert!(state::land(&mut rt.state, Ok(more)));
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.state.hover, hovered, "hover survives the refresh");
        assert!(rt.find("chart/tip").is_some(), "the tooltip never closes");
    }

    #[test]
    fn a_shorter_range_drops_a_hover_it_no_longer_has() {
        let mut rt = runtime();
        rt.state.hover = Some(140);
        assert!(state::land(&mut rt.state, Ok(fixture::overview(Range::D30))));
        assert_eq!(rt.state.hover, None);
    }

    #[test]
    fn picking_a_range_lights_its_word() {
        let mut rt = runtime();
        let (x, y) = rt.find("range/30d").expect("the 30d word");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.range, Range::D30);
    }
}
