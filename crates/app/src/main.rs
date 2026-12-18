//! TokenTrail 2: every AI token you burn while coding, in one native window.

#![forbid(unsafe_code)]

mod fixture;
mod format;
mod motion;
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
use crate::state::{Measure, Page, State};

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
    // Rune owns the title bar: the header is the window's grab area
    // (`shell::header`). Left to AppKit, a double-click on the bar zoomed
    // twice, AppKit's own and Rune's, and the window sprang straight back.
    spec.with_init(move || State::new(shared))
        .chrome(rune::Chrome { drag_regions: true, ..rune::Chrome::DEFAULT })
        .run();
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    s.reduce_motion.set(cx.is_reduced_motion());
    let body = match (s.page, s.models.card.is_some()) {
        (Page::Overview, _) => pages::overview::view(s, cx),
        (Page::Models, false) => pages::models::view(s, cx),
        (Page::Models, true) => pages::model_card::view(s, cx),
        (other, _) => unbuilt(other),
    };
    // Each view scrolls on its own, keyed apart, so a card opens at its top
    // and the list keeps its place underneath.
    let mut scroller = col()
        .key(state::scroll_key(s))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        // The page swaps whole in the frame of the click; its sections bring
        // themselves in (`shell::rise`).
        .transition(rune::Transition::none())
        .child(body);
    if s.page == Page::Models && s.models.card.is_none() {
        let offset = std::rc::Rc::clone(&s.models.list_offset);
        scroller = scroller.on_scroll_offset(move |pos| offset.set(pos.offset[1]));
    }
    // Escape backs out of a card, wherever focus is; on the list it clears the search.
    let scroller = scroller.on_escape(|s: &mut State, tx: &mut rune::Tx| {
        if s.models.card.is_some() {
            s.close_card(tx);
        } else if s.page == Page::Models && !s.models.search.text.is_empty() {
            s.models.search = rune::TextEdit::default();
        }
    });
    // The mouse's back button backs out of a card too.
    let scroller = scroller.on_button(|s: &mut State, button: rune::PointerButton, tx: &mut rune::Tx| {
        if button == rune::PointerButton::Back && s.models.card.is_some() {
            s.close_card(tx);
            return true;
        }
        false
    });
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
    ("models", |s| models_scene(s, Measure::Tokens)),
    ("models-cost", |s| models_scene(s, Measure::Cost)),
    ("models-search", |s| {
        models_scene(s, Measure::Tokens);
        s.models.search = rune::TextEdit::new("claude");
    }),
    ("models-open", |s| {
        models_scene(s, Measure::Tokens);
        s.models.open.insert(s.models.page.as_ref().unwrap().feed[0].key());
    }),
    ("model-card", |s| card_scene(s, Range::All, false, None)),
    ("model-card-layers", |s| card_scene(s, Range::All, true, Some(104))),
    ("model-card-30d", |s| card_scene(s, Range::D30, false, Some(12))),
    // The development database, read headlessly: real history, no window.
    // Models is loaded too, so a click across arrives as it does in the app.
    ("live", |s| {
        synced(s);
        s.overview = fixture::live(Range::All).map(Arc::new);
        s.models.page = fixture::live_models(Range::All).map(|(page, _)| Arc::new(page));
    }),
    ("live-models", |s| {
        synced(s);
        s.page = Page::Models;
        s.models.page = fixture::live_models(Range::All).map(|(page, _)| Arc::new(page));
    }),
    ("live-card", |s| {
        synced(s);
        s.page = Page::Models;
        if let Some((page, Some(card))) = fixture::live_models(Range::All) {
            s.models.page = Some(Arc::new(page));
            s.open_card(card.model.clone());
            s.models.snap = Some(state::CardSnap { model: card.model.clone(), range: Range::All, card: Some(Arc::new(card)) });
        }
    }),
];

fn models_scene(s: &mut State, measure: Measure) {
    synced(s);
    s.page = Page::Models;
    s.models.measure = measure;
    s.models.page = Some(Arc::new(fixture::models(Range::All)));
}

fn card_scene(s: &mut State, range: Range, layers: bool, hover: Option<usize>) {
    models_scene(s, Measure::Tokens);
    let card = fixture::model_card_for(range);
    s.open_card(card.model.clone());
    if let Some(ui) = s.models.card.as_mut() {
        ui.range = range;
        ui.running_total = layers;
        ui.rolling = layers;
        ui.hover = hover;
    }
    s.models.snap = Some(state::CardSnap { model: card.model.clone(), range, card: Some(Arc::new(card)) });
}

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

    fn models_runtime() -> Runtime<State> {
        let mut s = State::new(Arc::new(Shared::default()));
        s.page = Page::Models;
        s.models.page = Some(Arc::new(fixture::models(Range::All)));
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(s, view, (1240.0, 820.0), env);
        rt.frame(0.0);
        rt
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn settle(rt: &mut Runtime<State>) {
        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn a_row_opens_its_card_and_back_finds_the_list_as_it_was() {
        let mut rt = models_runtime();
        click(&mut rt, "models/measure/cost");
        click(&mut rt, "feed/2026-12-15/group/gpt-6.3-astra/line");
        assert_eq!(rt.state.models.measure, Measure::Cost);
        assert!(rt.state.models.open.contains("2026-12-15/group/gpt-6.3-astra"), "the group opened");

        // Scroll the list down a long way, then open the first row in view.
        let (x, y) = rt.find("models/head").unwrap();
        for _ in 0..12 {
            rt.wheel_xy(x, y, 0.0, -120.0);
            rt.frame(1.0 / 60.0);
        }
        settle(&mut rt);
        let scrolled = rt.scroll_offset_f64("page/models").unwrap().1;
        assert!(scrolled > 400.0, "the list scrolled ({scrolled})");
        assert!((rt.state.models.list_offset.get() as f64 - scrolled).abs() < 1.0, "and the state saw where to");

        let row = "models/row/claude-opus-4-6";
        click(&mut rt, row);
        let card = rt.state.models.card.as_ref().expect("the row opened its card");
        assert_eq!(card.model, "claude-opus-4-6");
        assert_eq!(card.range, Range::All, "the card opens at the list's range");
        assert_eq!(state::scroll_key(&rt.state), "page/models/card/claude-opus-4-6");

        // The card's back link: the list returns where it was, as it was.
        rt.update(|s, _| {
            s.models.snap = Some(state::CardSnap {
                model: "claude-opus-4-6".into(),
                range: Range::All,
                card: Some(Arc::new(fixture::model_card_for(Range::All))),
            })
        });
        settle(&mut rt);
        click(&mut rt, "card/back");
        settle(&mut rt);
        assert!(rt.state.models.card.is_none());
        assert_eq!(rt.state.models.measure, Measure::Cost);
        assert!(rt.state.models.open.contains("2026-12-15/group/gpt-6.3-astra"));
        let back = rt.scroll_offset_f64("page/models").unwrap().1;
        assert!((back - scrolled).abs() < 1.0, "back at {scrolled}, not {back}");
    }

    #[test]
    fn escape_the_back_button_and_the_nav_word_leave_a_card() {
        let mut rt = models_runtime();
        rt.update(|s, _| s.open_card("gpt-6.3-astra".into()));
        rt.frame(1.0 / 60.0);
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.models.card.is_none(), "Escape closed the card");

        rt.update(|s, _| s.open_card("gpt-6.3-astra".into()));
        rt.frame(1.0 / 60.0);
        click(&mut rt, "nav/models");
        assert!(rt.state.models.card.is_none(), "the models word went back to the list");
        assert_eq!(rt.state.page, Page::Models);

        // So does the mouse's back button.
        rt.update(|s, _| s.open_card("gpt-6.3-astra".into()));
        rt.frame(1.0 / 60.0);
        rt.button_down(600.0, 400.0, rune::PointerButton::Back);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.models.card.is_none(), "the back button closed the card");

        // On the list, Escape clears a search.
        rt.update(|s, _| s.models.search = rune::TextEdit::new("claude"));
        rt.frame(1.0 / 60.0);
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.models.search.text.is_empty());
    }

    #[test]
    fn a_search_filters_the_table_and_keeps_true_ranks() {
        let mut rt = models_runtime();
        rt.update(|s, _| s.models.search = rune::TextEdit::new("gemini"));
        settle(&mut rt);
        assert!(rt.find("models/row/gemini-4-argon").is_some());
        assert!(rt.find("models/row/claude-opus-5-5").is_none(), "other models are filtered out");
        // A measure switch re-sorts what is already there: the query key holds
        // only the range and the data's generation.
        click(&mut rt, "models/measure/calls");
        assert_eq!(rt.state.models.measure, Measure::Calls);
        assert!(rt.find("models/row/gemini-4-argon").is_some());
    }

    #[test]
    fn overview_bars_open_cards() {
        let mut rt = runtime();
        let model = rt.state.overview.as_ref().unwrap().top_models[0].model.clone();
        click(&mut rt, &format!("model/{model}"));
        assert_eq!(rt.state.page, Page::Models);
        assert_eq!(rt.state.models.card.as_ref().map(|c| c.model.as_str()), Some(model.as_str()));
    }

    #[test]
    fn a_card_refresh_keeps_its_hover_and_an_identical_one_lands_nothing() {
        let mut rt = models_runtime();
        let card = fixture::model_card_for(Range::All);
        let landed = card.clone();
        rt.update(move |s, _| {
            s.open_card(landed.model.clone());
            assert!(state::land_card(s, (landed.model.clone(), Range::All, Ok(Some(landed)))));
        });
        settle(&mut rt);
        let (x, y) = rt.find("daily/hover").expect("the chart's pointer layer");
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
        let hovered = rt.state.models.card.as_ref().unwrap().hover;
        assert!(hovered.is_some());
        assert!(rt.find("daily/tip").is_some(), "the tooltip opened");

        let before = Arc::clone(rt.state.models.snap.as_ref().unwrap().card.as_ref().unwrap());
        assert!(!state::land_card(&mut rt.state, (card.model.clone(), Range::All, Ok(Some(card.clone())))));
        assert!(Arc::ptr_eq(&before, rt.state.models.snap.as_ref().unwrap().card.as_ref().unwrap()));

        let mut more = card.clone();
        more.tokens += 5_000;
        more.days.last_mut().unwrap().tokens += 5_000;
        let name = card.model.clone();
        rt.update(move |s, _| assert!(state::land_card(s, (name, Range::All, Ok(Some(more))))));
        settle(&mut rt);
        assert_eq!(rt.state.models.card.as_ref().unwrap().hover, hovered, "hover survives the refresh");
        assert!(rt.find("daily/tip").is_some());

        // A card for a model that has since closed is kept for when it opens
        // again, but changes nothing on screen.
        rt.update(|s, tx| s.close_card(tx));
        assert!(!state::land_card(&mut rt.state, (card.model.clone(), Range::All, Ok(Some(card.clone())))));
        assert_eq!(rt.state.models.snap.as_ref().and_then(|s| s.card.as_deref()), Some(&card));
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

    /// TT1's count: a measure switch runs each top-6 figure from what it
    /// showed to its new value over 1.1 s on an ease-out, then lets the
    /// window rest. `poll` drives it, so the test calls `poll` itself.
    #[test]
    fn a_measure_switch_counts_its_figures_then_rests() {
        let mut s = State::new(Arc::new(Shared::default()));
        s.page = Page::Models;
        s.models.page = Some(Arc::new(fixture::models(Range::All)));
        let page = Arc::clone(s.models.page.as_ref().unwrap());
        let top = page.rows.iter().find(|r| r.cost_usd.is_some_and(|c| c > 0.0)).unwrap();
        let key = format!("share/{}", top.model);
        let (tokens, cost) = (top.tokens as f64, top.cost_usd.unwrap());
        s.set_measure(Measure::Cost);
        let at = |s: &mut State, t: f64| state::poll(s, t, &mut rune::Tx::at(t));

        assert!(at(&mut s, 1.0), "the first frame starts the count");
        assert_eq!(s.counted(&key, cost), tokens, "from the token figure");
        assert!(at(&mut s, 1.4));
        let mid = s.counted(&key, cost);
        assert!(mid < tokens && mid > cost * 1000.0, "sweeping down through the billions: {mid}");
        assert!(at(&mut s, 1.0 + state::MEASURE_SECS));
        assert!(s.counter.is_none());
        assert_eq!(s.counted(&key, cost), cost, "it lands on the cost");
        assert!(!at(&mut s, 3.0), "and then the window rests");

        // Switching back mid-count starts from what is on screen.
        s.set_measure(Measure::Tokens);
        assert!(at(&mut s, 4.0));
        assert!(at(&mut s, 4.3));
        s.set_measure(Measure::Calls);
        let from = s.counter.as_ref().unwrap().from[&key];
        assert!(from > cost && from < tokens, "{from}");
    }

    /// TT1's AnimatedNumber: a page that arrives with its numbers counts
    /// each up from zero, where it stands, in 0.9 s; a sync that changes no
    /// figure counts nothing; Reduce Motion shows the values at once.
    #[test]
    fn a_page_counts_its_figures_up_as_it_arrives() {
        let mut s = State::new(Arc::new(Shared::default()));
        let overview = fixture::overview(Range::All);
        let total = overview.total_tokens as f64;
        s.overview = Some(Arc::new(overview.clone()));
        s.models.page = Some(Arc::new(fixture::models(Range::All)));
        let at = |s: &mut State, t: f64| state::poll(s, t, &mut rune::Tx::at(t));
        let mut tx = rune::Tx::at(0.0);

        s.go(Page::Models, &mut tx);
        assert!(at(&mut s, 1.0));
        assert_eq!(s.counted("stat/avg", 500.0), 0.0, "from zero");
        assert!(at(&mut s, 1.3));
        let mid = s.counted("stat/avg", 500.0);
        assert!(mid > 100.0 && mid < 500.0, "a third of the way in, well along the ease-out: {mid}");
        assert!(at(&mut s, 1.0 + state::ARRIVE_SECS));
        assert!(!at(&mut s, 2.5), "then rests");

        // Overview's snapshot is already here: it counts on arrival too.
        s.go(Page::Overview, &mut tx);
        assert!(at(&mut s, 3.0));
        assert_eq!(s.counted("hero/tokens", total), 0.0);
        assert!(at(&mut s, 3.0 + state::ARRIVE_SECS));
        assert!(!at(&mut s, 4.5));

        // A sync whose figures match what is shown counts nothing; one that
        // moves a figure counts it from what it showed.
        let mut moved = overview.clone();
        moved.busiest = None;
        let from = s.figures();
        assert!(state::land(&mut s, Ok(moved.clone())));
        state::settle_count(&mut s, true, false, false, Some(from));
        assert!(s.counter.is_none());
        moved.total_tokens += 1_000_000;
        let from = s.figures();
        assert!(state::land(&mut s, Ok(moved)));
        state::settle_count(&mut s, true, false, false, Some(from));
        assert_eq!(s.counter.as_ref().map(|c| (c.secs, c.from["hero/tokens"])), Some((state::SYNC_SECS, total)));
        assert!(at(&mut s, 4.6));
        assert!(at(&mut s, 4.6 + state::SYNC_SECS));

        s.reduce_motion.set(true);
        s.go(Page::Models, &mut tx);
        assert!(at(&mut s, 5.0), "the count is dropped");
        assert!(s.counter.is_none());
        assert_eq!(s.counted("stat/avg", 500.0), 500.0);
    }

    #[test]
    fn a_share_bar_gives_its_exact_figure_on_hover() {
        let mut rt = models_runtime();
        let model = fixture::models(Range::All).rows[0].model.clone();
        let (x, y) = rt.find(&format!("share/{model}")).expect("the leader's bar");
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.models.share_hover.as_deref(), Some(model.as_str()));
        assert!(rt.find(&format!("share/{model}/tip")).is_some(), "the exact figure shows");
        rt.pointer_move(600.0, 760.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.models.share_hover, None);
        assert!(rt.find(&format!("share/{model}/tip")).is_none());
    }

    /// A model idle for a fortnight shows one quiet column for it, not
    /// fourteen empty days; a two-day gap stays as two empty days.
    #[test]
    fn a_cards_idle_runs_fold_into_quiet_columns() {
        let mut rt = models_runtime();
        let mut card = fixture::model_card_for(Range::All);
        for i in (40..54).chain(80..82) {
            let d = &mut card.days[i];
            d.tokens = 0;
            d.calls = 0;
            d.cost_usd = None;
        }
        let (quiet, gap) = (card.days[40].date.clone(), card.days[80].date.clone());
        let landed = card.clone();
        rt.update(move |s, _| {
            s.open_card(landed.model.clone());
            state::land_card(s, (landed.model.clone(), Range::All, Ok(Some(landed))));
        });
        settle(&mut rt);
        assert!(rt.find(&format!("daily/quiet/{quiet}")).is_some(), "fourteen idle days fold");
        assert!(rt.find(&format!("daily/slot/{}", card.days[46].date)).is_none());
        assert!(rt.find(&format!("daily/quiet/{gap}")).is_none(), "a two-day gap does not");
        assert!(rt.find(&format!("daily/slot/{}", card.days[39].date)).is_some());
    }

    /// The header is the title bar: a press there moves the window and a
    /// double press zooms it exactly once (the app owns the bar, so AppKit
    /// no longer zooms it a second time). The nav and the page keep their
    /// presses.
    #[test]
    fn the_header_is_the_title_bar_and_zooms_once() {
        use rune::TitlebarAction;
        let mut rt = runtime();
        let click = |rt: &mut rune::Runtime<State>, x: f32, y: f32| {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
        };

        let (bar_x, bar_y) = (300.0, 12.0);
        click(&mut rt, bar_x, bar_y);
        assert_eq!(rt.take_titlebar_action(), Some(TitlebarAction::Drag));
        click(&mut rt, bar_x, bar_y);
        assert_eq!(rt.take_titlebar_action(), Some(TitlebarAction::DoubleClick));
        assert_eq!(rt.take_titlebar_action(), None);

        let (x, y) = rt.find("nav/models").expect("the models word");
        click(&mut rt, x, y);
        assert_eq!(rt.take_titlebar_action(), None);
        assert_eq!(rt.state.page, Page::Models);

        click(&mut rt, 620.0, 400.0);
        assert_eq!(rt.take_titlebar_action(), None);
    }
}
