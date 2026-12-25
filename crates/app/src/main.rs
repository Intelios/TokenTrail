//! TokenTrail 2: every AI token you burn while coding, in one native window.

#![forbid(unsafe_code)]
// A release build on Windows is a window, with no console behind it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod aurora;
mod fixture;
mod format;
#[cfg(target_os = "macos")]
mod instance;
mod motion;
mod pages;
mod service;
mod settings;
mod shell;
mod state;
mod theme;
mod view_prefs;
mod widgets;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use rune::{AppSpec, Cx, El, ScrollSpec, col};
use tt_core::pages::overview::Range;

use crate::service::{Options, Shared};
use crate::state::{Measure, Page, Place, State};
use crate::view_prefs::{DEFAULT_WINDOW_SIZE, MIN_WINDOW_SIZE};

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

/// Run as the installer or the uninstaller, do that and exit; return at once on
/// an ordinary launch. No data folder is named, so uninstalling can never delete
/// the history: for most of it this database is the only copy.
#[cfg(windows)]
fn install_if_asked() {
    use rune_update::win_install::{ProductSpec, run_if_asked_with_product};
    run_if_asked_with_product(
        || {
            let spec = ProductSpec::new("TokenTrail", "com.tokentrail.app", "tokentrail.exe", env!("CARGO_PKG_VERSION"))
                .with_publisher("Intelios")
                .with_homepage("https://github.com/Intelios/TokenTrail")
                .with_scheme("tokentrail");
            Some(spec)
        },
        || None,
    );
}

fn main() {
    #[cfg(windows)]
    install_if_asked();
    const APP_ID: &str = "com.tokentrail.app";
    rune::set_app_id(APP_ID);
    rune::url_schemes(["tokentrail"]);
    let args: Vec<String> = std::env::args().collect();
    let headless = args.iter().any(|a| HEADLESS_FLAGS.contains(&a.as_str()));
    if !headless && !rune::single_instance(APP_ID) {
        return;
    }
    #[cfg(target_os = "macos")]
    let _instance = if !headless {
        match instance::claim() {
            Some(guard) => Some(guard),
            None => return,
        }
    } else {
        None
    };
    rune::prewarm_gpu();
    let shared = Arc::new(Shared::default());
    let prefs = if headless { rune::prefs::Prefs::memory() } else { rune::prefs::Prefs::open(APP_ID) };
    shared.keep_prices.store(view_prefs::load_keep_prices(&prefs), Ordering::SeqCst);
    if !headless {
        let merge_tt1 = args.iter().any(|a| a == "--merge-tt1") || std::env::var_os("TT_MERGE_TT1").is_some();
        let db = std::env::var_os("TOKENTRAIL_DB").map(std::path::PathBuf::from);
        service::start(Arc::clone(&shared), Options { dev: cfg!(debug_assertions), db, merge_tt1 });
    }

    let start_size = view_prefs::load_window_size(&prefs).unwrap_or(DEFAULT_WINDOW_SIZE);
    let mut spec = AppSpec::without_init("TokenTrail", start_size.points(), view);
    spec.min_size = Some(MIN_WINDOW_SIZE.points());
    spec.fonts = FONTS;
    spec.families = ("Geist", "Geist Mono");
    spec.scenes = SCENES;
    spec.setup = Some(|s: &mut State, waker| s.set_waker(waker));
    spec.poll = Some(state::poll);
    // Rune owns the title bar: the header is the window's grab area
    // (`shell::header`). Left to AppKit, a double-click on the bar zoomed
    // twice, AppKit's own and Rune's, and the window sprang straight back.
    spec.with_init(move || State::with_prefs(shared, prefs))
        .chrome(rune::Chrome {
            drag_regions: true,
            traffic_lights: Some(shell::TRAFFIC_LIGHTS),
            ..rune::Chrome::DEFAULT
        })
        .compositor(aurora::Aurora::default())
        .on_open_url(state::open_url)
        .on_window_geometry(|s: &mut State, geometry, _| s.note_window_geometry(geometry))
        .on_focus(|s: &mut State, on, tx| s.swirl.focus(on, tx))
        .on_close(|s: &mut State, _| s.flush_prefs())
        .on_quit(|s: &mut State, _| s.flush_prefs())
        .on_window({
            let mut fit_initial = Some(start_size);
            move |handle: &rune::WindowHandle| {
                let Some(size) = fit_initial.take() else { return };
                let Some(display) = handle.display() else { return };
                let (width, height) = size.points();
                let chrome = handle.outer_size().map_or((0.0, 0.0), |(outer_w, outer_h)| {
                    ((outer_w - width).max(0.0), (outer_h - height).max(0.0))
                });
                let (_, work_area) = display.work_area();
                let Some(fitted) = size.fit_to_work_area(work_area, display.scale, chrome, MIN_WINDOW_SIZE) else {
                    return;
                };
                if fitted != size {
                    handle.resize_instant(fitted.points());
                }
            }
        })
        .run();
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    s.reduce_motion.set(cx.is_reduced_motion());
    let body = match s.place() {
        Place::Page(Page::Overview) => pages::overview::view(s, cx),
        Place::Page(Page::Models) => pages::models::view(s, cx),
        Place::Model { .. } => pages::model_card::view(s, cx),
        Place::Page(Page::Families) => pages::families::view(s, cx),
        Place::Family { .. } => pages::family_card::view(s, cx),
        Place::Page(Page::Projects) => pages::projects::view(s, cx),
        Place::Project { .. } => pages::project_card::view(s, cx),
        Place::Page(Page::Trends) => pages::trends::view(s, cx),
        Place::Page(Page::Activity) => pages::activity::view(s, cx),
        Place::Page(Page::Compare) => pages::compare::view(s, cx),
        Place::Page(Page::WackCode) => pages::wackcode::view(s, cx),
        Place::Page(Page::WackChatter) => pages::wackchatter::view(s, cx),
        Place::Character { .. } => pages::character_card::view(s, cx),
        Place::Page(Page::Settings) => pages::settings::view(s, cx),
    };
    // Settings fills the window and scrolls its own lists.
    if s.page == Page::Settings {
        let body = body.on_escape(|s: &mut State, _: &mut rune::Tx| s.settings_escape());
        return shell::view(s, cx, body);
    }
    // Each view scrolls on its own, keyed apart, so a card opens at its top
    // and the list keeps its place underneath.
    let offset = std::rc::Rc::clone(&s.offset);
    let scroller = col()
        .key(state::scroll_key(s))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        // The page swaps whole in the frame of the click; its sections bring
        // themselves in (`shell::rise`).
        .transition(rune::Transition::none())
        .child(body)
        // Where the view is scrolled to, so Back can put it there again.
        .on_scroll_offset(move |pos| offset.set(pos.offset[1]));
    // Escape goes back where a card was opened from, wherever focus is; on a
    // list it closes the swatches, then clears the search.
    let scroller = scroller.on_escape(|s: &mut State, tx: &mut rune::Tx| match s.place() {
        Place::Model { .. } | Place::Project { .. } | Place::Family { .. } | Place::Character { .. } => {
            s.back(tx);
        }
        Place::Page(Page::Compare) if s.compare.choosing.is_some() => {
            if !s.compare.search_first.text.is_empty() || !s.compare.search_second.text.is_empty() {
                s.compare.search_first = rune::TextEdit::default();
                s.compare.search_second = rune::TextEdit::default();
            } else if let Some(m) = s.compare.page.as_ref().and_then(|p| p.matchup.as_ref()) {
                // Abandon a pending pick by restoring the pair the board shows.
                let prior_first = s.compare.first.clone();
                if prior_first.as_deref() == Some(m.second.model.as_str()) {
                    s.compare.first = Some(m.second.model.clone());
                    s.compare.second = Some(m.first.model.clone());
                } else {
                    s.compare.first = Some(m.first.model.clone());
                    s.compare.second = Some(m.second.model.clone());
                }
                s.compare.choosing = None;
                s.compare.search_first = rune::TextEdit::default();
                s.compare.search_second = rune::TextEdit::default();
                s.compare.preview = None;
            }
        }
        Place::Page(Page::Projects) if s.projects.picking.is_some() => s.projects.picking = None,
        Place::Page(Page::Families) if s.families.card.as_ref().is_some_and(|c| !c.search.text.is_empty()) => {
            if let Some(card) = s.families.card.as_mut() {
                card.search = rune::TextEdit::default();
            }
        }
        Place::Page(Page::Projects) if !s.projects.search.text.is_empty() => s.projects.search = rune::TextEdit::default(),
        _ => {}
    });
    // The mouse's back button goes back too.
    let scroller = scroller.on_button(|s: &mut State, button: rune::PointerButton, tx: &mut rune::Tx| {
        button == rune::PointerButton::Back && s.back(tx)
    });
    shell::view(s, cx, scroller)
}

/// Sections not rebuilt yet: an empty void page.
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
    ("models-open", |s| {
        models_scene(s, Measure::Tokens);
        s.models.open.insert(s.models.page.as_ref().unwrap().all.feed[0].key());
    }),
    ("models-open-weights", |s| {
        models_scene(s, Measure::Tokens);
        s.models.show = Some(tt_core::weights::Weights::Open);
    }),
    ("families", |s| {
        synced(s);
        s.page = Page::Families;
        s.families.page = Some(Arc::new(fixture::families(Range::All)));
    }),
    ("families-hover", |s| {
        synced(s);
        s.page = Page::Families;
        let page = fixture::families(Range::All);
        if let Some(top) = page.rows.iter().filter(|r| !r.is_other).max_by_key(|r| r.tokens) {
            s.families.share_hover = Some(top.family.clone());
        }
        s.families.page = Some(Arc::new(page));
    }),
    ("families-open", |s| {
        synced(s);
        s.page = Page::Families;
        let page = fixture::families(Range::All);
        if let Some(top) = page.rows.iter().find(|r| !r.is_other) {
            s.families.open.insert(top.family.clone());
        }
        s.families.page = Some(Arc::new(page));
    }),
    ("family-card", |s| family_card_scene(s, Range::All)),
    ("family-card-handovers", |s| {
        family_card_scene(s, Range::All);
        s.open_handover_editor();
        s.use_first_day_handovers();
        if let Some(edit) = s.families.card.as_mut().and_then(|ui| ui.handover_edit.as_mut()) {
            edit.pick = edit.rows.first().map(|h| h.model.clone());
        }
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
    ("live-families", |s| {
        synced(s);
        s.page = Page::Families;
        s.families.page = fixture::live_families(Range::All).map(|(page, _)| Arc::new(page));
    }),
    ("live-families-open", |s| {
        synced(s);
        s.page = Page::Families;
        if let Some((page, _)) = fixture::live_families(Range::All) {
            if let Some(top) = page.rows.iter().find(|r| !r.is_other) {
                s.families.open.insert(top.family.clone());
            }
            s.families.page = Some(Arc::new(page));
        }
    }),
    ("live-family-card", |s| {
        synced(s);
        if let Some((page, Some(card))) = fixture::live_families(Range::All) {
            s.page = Page::Families;
            s.families.page = Some(Arc::new(page));
            s.open_family(card.family.clone());
            s.families.snap = Some(state::FamilyCardSnap { family: card.family.clone(), range: Range::All, card: Some(Arc::new(card)) });
        }
    }),
    ("projects", |s| projects_scene(s, Range::All)),
    ("projects-30d", |s| projects_scene(s, Range::D30)),
    ("projects-filtered", |s| {
        projects_scene(s, Range::All);
        s.projects.stack = Some("rust".into());
    }),
    ("projects-hover", |s| {
        projects_scene(s, Range::All);
        s.projects.row_hover = Some("/Users/me/dev/rune-playground".into());
    }),
    ("projects-chart-hover", |s| {
        projects_scene(s, Range::All);
        s.projects.hover = Some(70);
    }),
    ("projects-highlight", |s| {
        projects_scene(s, Range::All);
        s.projects.highlight_pinned = true;
    }),
    ("projects-pick", |s| {
        projects_scene(s, Range::All);
        s.projects.picking = Some("/Users/me/dev/rune-playground".into());
    }),
    ("project-card", |s| project_card_scene(s, "/Users/me/Documents/GitHub/TokenTrail", Range::All, |_| {})),
    ("project-card-layers", |s| {
        project_card_scene(s, "/Users/me/Documents/GitHub/TokenTrail", Range::All, |ui| {
            ui.running_total = true;
            ui.rolling = true;
            ui.hover = Some(80);
        })
    }),
    ("project-card-edit", |s| {
        project_card_scene(s, "/Users/me/dev/rune-playground", Range::All, |ui| {
            ui.editing = true;
            ui.picking = true;
        })
    }),
    ("project-card-unknown", |s| project_card_scene(s, "unknown", Range::D30, |_| {})),
    ("live-projects", |s| {
        synced(s);
        s.page = Page::Projects;
        s.projects.page = fixture::live_projects(Range::All).map(|(page, _)| Arc::new(page));
    }),
    ("live-project-card", |s| {
        synced(s);
        if let Some((page, Some(card))) = fixture::live_projects(Range::All) {
            s.projects.page = Some(Arc::new(page));
            s.open_project(card.project.clone());
            s.projects.snap = Some(state::ProjectSnap { project: card.project.clone(), range: Range::All, card: Some(Arc::new(card)) });
        }
    }),
    ("trends", |s| trends_scene(s, Range::All)),
    // Overview, with Trends ready to arrive: script a press on "nav/trends".
    ("trends-arrive", |s| {
        synced(s);
        s.overview = Some(Arc::new(fixture::overview(Range::All)));
        s.trends.page = Some(Arc::new(fixture::trends(Range::All)));
    }),
    ("trends-90d", |s| trends_scene(s, Range::D90)),
    ("trends-30d", |s| trends_scene(s, Range::D30)),
    ("trends-harnesses", |s| {
        trends_scene(s, Range::All);
        s.trends.mode = state::RidgeMode::Harnesses;
    }),
    ("trends-seat-hover", |s| {
        trends_scene(s, Range::All);
        let runs = s.trends.page.as_ref().map_or(0, |p| p.seats[0].runs.len());
        s.trends.seat = Some((0, runs.saturating_sub(2)));
    }),
    ("trends-low-seat-hover", |s| {
        trends_scene(s, Range::All);
        s.trends.seat = Some((4, 3));
    }),
    ("trends-ridge-hover", |s| {
        trends_scene(s, Range::All);
        s.trends.ridge = Some(100);
    }),
    ("trends-month-hover", |s| {
        trends_scene(s, Range::All);
        s.trends.bucket = Some(13);
    }),
    ("live-trends", |s| {
        synced(s);
        s.page = Page::Trends;
        s.trends.page = fixture::live_trends(Range::All).map(Arc::new);
    }),
    ("activity", |s| activity_scene(s, Range::All)),
    ("activity-30d", |s| activity_scene(s, Range::D30)),
    ("activity-hover", |s| {
        activity_scene(s, Range::All);
        s.activity.peak = Some(0);
    }),
    ("live-activity", |s| {
        synced(s);
        s.page = Page::Activity;
        s.activity.page = fixture::live_activity().map(Arc::new);
    }),
    ("wackcode", |s| wackcode_scene(s, None, false)),
    ("wackcode-focus", |s| wackcode_scene(s, Some("subagent"), false)),
    ("wackcode-hover", |s| {
        wackcode_scene(s, None, false);
        s.wackcode.hover = Some(90);
    }),
    ("wackcode-chat", |s| wackcode_scene(s, None, true)),
    ("live-wackcode", |s| {
        synced(s);
        s.page = Page::WackCode;
        s.wackcode.range = Range::All;
        s.wackcode.page = fixture::live_wackcode(Range::All).map(Arc::new);
    }),
    ("settings", |s| settings_scene(s, fixture::settings())),
    ("settings-merge", |s| {
        settings_scene(s, fixture::settings());
        for name in ["claude-opus-5-5", "claude-opus-5", "claude-opus-4-8"] {
            s.settings_tick(name);
        }
    }),
    ("settings-merge-one", |s| {
        settings_scene(s, fixture::settings());
        s.settings_tick("gpt-6-sol");
    }),
    ("settings-offers", |s| {
        settings_scene(s, fixture::settings());
        s.settings_offers();
    }),
    ("settings-rename", |s| {
        settings_scene(s, fixture::settings());
        s.settings.rename = Some(rune::TextEdit::new("claude-opus-5-5"));
    }),
    ("settings-hidden", |s| {
        settings_scene(s, fixture::settings());
        s.settings_show(settings::Show::Hidden);
    }),
    ("settings-split", |s| {
        settings_scene(s, fixture::settings());
        s.settings_row("deepseek-v4.1-flash-1017", true);
        s.start_split("deepseek-flash");
    }),
    ("settings-split-hover", |s| {
        settings_scene(s, fixture::settings());
        s.settings_row("deepseek-v4.1-flash-1017", true);
        s.start_split("deepseek-flash");
        if let Some(split) = s.settings.split.as_mut() {
            split.hover = Some(58);
        }
    }),
    ("settings-split-naming", |s| {
        settings_scene(s, fixture::settings());
        s.settings_row("deepseek-v4.1-flash-1017", true);
        s.start_split("deepseek-flash");
        let day = tt_core::pages::model_names::local_day(jiff::Timestamp::now().as_millisecond()) - 30;
        if let Some(split) = s.settings.split.as_mut() {
            split.naming = Some((tt_core::pages::model_names::day_start(day), rune::TextEdit::new("deepseek-v4.1-flash-11")));
        }
    }),
    ("settings-undo", |s| {
        settings_scene(s, fixture::settings());
        s.hide_model("gpt-5.5");
    }),
    ("settings-projects", |s| {
        settings_scene(s, fixture::settings());
        s.settings_tab(settings::Tab::Projects);
    }),
    ("settings-projects-merge", |s| {
        settings_scene(s, fixture::settings());
        s.settings_tab(settings::Tab::Projects);
        for project in s.settings.folders.clone().unwrap().projects.iter().skip(3).take(2) {
            s.settings_tick(&project.project);
        }
    }),
    ("settings-projects-offers", |s| {
        settings_scene(s, fixture::settings());
        s.settings_tab(settings::Tab::Projects);
        s.settings_offers();
    }),
    ("settings-ignored", |s| {
        settings_scene(s, fixture::settings());
        s.settings_tab(settings::Tab::Projects);
        s.settings_show(settings::Show::Ignored);
    }),
    ("settings-sources", |s| {
        settings_scene(s, fixture::settings());
        s.settings_tab(settings::Tab::Sources);
    }),
    ("settings-synced", |s| {
        settings_scene(s, fixture::settings());
        s.settings_tab(settings::Tab::Sources);
        s.settings.synced = true;
        s.settings.pass.stats = vec![("claude_code".into(), Ok(14)), ("wackcode".into(), Ok(6)), ("codex".into(), Ok(0)), ("devin".into(), Err("read sessions.db: locked".into()))];
        s.settings.export = Some(service::Export::Done("/tmp/tokentrail-2026-12-19.csv".into()));
        s.shared.prices.lock().unwrap().failed = Some("Couldn't reach models.dev.".into());
        s.shared.keep_prices.store(false, Ordering::SeqCst);
        s.settings.prices = s.shared.prices.lock().unwrap().clone();
    }),
    ("live-settings", |s| live_settings_scene(s)),
    ("live-settings-projects", |s| {
        live_settings_scene(s);
        s.settings_tab(settings::Tab::Projects);
    }),
    ("live-settings-offers", |s| {
        live_settings_scene(s);
        s.settings_offers();
    }),
    ("live-settings-moved", |s| {
        live_settings_scene(s);
        s.settings_tab(settings::Tab::Projects);
        s.settings_offers();
    }),
    ("live-settings-sources", |s| {
        live_settings_scene(s);
        s.settings_tab(settings::Tab::Sources);
    }),
    ("wackchatter", |s| wackchatter_scene(s)),
    ("wackchatter-focus", |s| {
        wackchatter_scene(s);
        s.wackchatter.focus = Some("summary".into());
    }),
    ("wackchatter-hover", |s| {
        wackchatter_scene(s);
        s.wackchatter.hover_bucket = Some(12);
    }),
    ("wackchatter-hour", |s| {
        wackchatter_scene(s);
        s.wackchatter.hover_hour = Some(22);
    }),
    ("wackchatter-all", |s| {
        wackchatter_scene(s);
        s.wackchatter.all_cast = true;
    }),
    ("wackchatter-portraits", |s| {
        wackchatter_scene(s);
        if let Some(lib) = s.wackchatter.library.clone() {
            for ch in lib.characters.iter().take(9) {
                let (r, g, b) = (((ch.color >> 16) & 255) as u8, ((ch.color >> 8) & 255) as u8, (ch.color & 255) as u8);
                let mut rgba = Vec::with_capacity(120 * 180 * 4);
                for y in 0..180u32 {
                    for x in 0..120u32 {
                        let t = (x as f32 / 120.0 * 0.5 + y as f32 / 180.0 * 0.5).clamp(0.0, 1.0);
                        rgba.extend_from_slice(&[
                            (r as f32 * (0.45 + 0.55 * t)) as u8,
                            (g as f32 * (0.45 + 0.55 * t)) as u8,
                            (b as f32 * (0.45 + 0.55 * t)) as u8,
                            255,
                        ]);
                    }
                }
                s.wackchatter.portraits.insert(
                    (lib.id.clone(), ch.id.clone(), ch.portrait_version),
                    rune::Pixels::from_rgba(120, 180, rgba),
                );
            }
        }
    }),
    ("live-wackchatter", |s| {
        synced(s);
        s.page = Page::WackChatter;
        s.wackchatter.range = Range::All;
        if let Some((lib, page)) = fixture::live_wackchatter(Range::All) {
            s.wackchatter.library = Some(Arc::new(lib));
            s.wackchatter.range_snap = Some(Arc::new(page));
            live_portraits(s);
        }
    }),
    ("character", |s| character_scene(s, Range::All, |_| {})),
    ("character-30d", |s| character_scene(s, Range::D30, |_| {})),
    ("character-layers", |s| {
        character_scene(s, Range::All, |ui| {
            ui.running_total = true;
            ui.rolling = true;
            ui.hover = Some(20);
        })
    }),
    ("live-character", |s| {
        synced(s);
        s.page = Page::WackChatter;
        s.wackchatter.range = Range::All;
        if let Some((lib, page)) = fixture::live_wackchatter(Range::All)
            && let Some(id) = std::env::var("TT_CHARACTER").ok().or_else(|| lib.top_character.clone())
        {
            s.wackchatter.library = Some(Arc::new(lib));
            s.wackchatter.range_snap = Some(Arc::new(page));
            live_portraits(s);
            s.open_character(id.clone());
            s.wackchatter.snap = fixture::live_character(&id, Range::All).map(Arc::new);
        }
    }),
    ("compare", |s| {
        synced(s);
        s.page = Page::Compare;
        let page = fixture::compare();
        if let Some(m) = &page.matchup {
            s.compare.first = Some(m.first.model.clone());
            s.compare.second = Some(m.second.model.clone());
            s.compare.choosing = None;
        }
        s.compare.page = Some(Arc::new(page));
    }),
    ("compare-milestone-hover", |s| {
        synced(s);
        s.page = Page::Compare;
        let page = fixture::compare();
        if let Some(m) = &page.matchup {
            s.compare.first = Some(m.first.model.clone());
            s.compare.second = Some(m.second.model.clone());
            s.compare.choosing = None;
        }
        s.compare.milestone_hover = Some(18);
        s.compare.page = Some(Arc::new(page));
    }),
    ("compare-milestones-sameday", |s| {
        synced(s);
        s.page = Page::Compare;
        let page = fixture::compare_sameday();
        if let Some(m) = &page.matchup {
            s.compare.first = Some(m.first.model.clone());
            s.compare.second = Some(m.second.model.clone());
            s.compare.choosing = None;
        }
        s.compare.page = Some(Arc::new(page));
    }),
    ("compare-milestones-linear", |s| {
        synced(s);
        s.page = Page::Compare;
        let page = fixture::compare_sameday();
        if let Some(m) = &page.matchup {
            s.compare.first = Some(m.first.model.clone());
            s.compare.second = Some(m.second.model.clone());
            s.compare.choosing = None;
        }
        s.compare.milestone_scale = state::MilestoneScale::Linear;
        s.compare.page = Some(Arc::new(page));
    }),
    ("live-compare", |s| {
        synced(s);
        s.page = Page::Compare;
        if let Some(page) = fixture::live_compare(Range::All, tt_core::pages::compare::Spend::Ten) {
            if let Some(m) = &page.matchup {
                s.compare.first = Some(m.first.model.clone());
                s.compare.second = Some(m.second.model.clone());
                s.compare.choosing = None;
            }
            s.compare.page = Some(Arc::new(page));
        }
    }),
    ("live-compare-meet", |s| compare_live_scene(s, state::CompareLens::Meet, state::RaceMode::Daily)),
    ("live-compare-rhythm", |s| compare_live_scene(s, state::CompareLens::Rhythm, state::RaceMode::Daily)),
    ("live-compare-running", |s| compare_live_scene(s, state::CompareLens::Tape, state::RaceMode::Running)),
    ("live-compare-chooser", |s| {
        synced(s);
        s.page = Page::Compare;
        if let Some(page) = fixture::live_compare(Range::All, tt_core::pages::compare::Spend::Ten) {
            s.compare.first = None;
            s.compare.second = None;
            s.compare.choosing = Some(state::CompareSide::First);
            s.compare.page = Some(Arc::new(tt_core::pages::compare::ComparePage { matchup: None, ..page }));
        }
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

fn compare_live_scene(s: &mut State, lens: state::CompareLens, mode: state::RaceMode) {
    synced(s);
    s.page = Page::Compare;
    if let Some(page) = fixture::live_compare(Range::All, tt_core::pages::compare::Spend::Ten) {
        if let Some(m) = &page.matchup {
            s.compare.first = Some(m.first.model.clone());
            s.compare.second = Some(m.second.model.clone());
            s.compare.choosing = None;
        }
        s.compare.lens = lens;
        s.compare.mode = mode;
        s.compare.page = Some(Arc::new(page));
    }
}

fn models_scene(s: &mut State, measure: Measure) {
    synced(s);
    s.page = Page::Models;
    s.models.measure = measure;
    s.models.page = Some(Arc::new(fixture::models(Range::All)));
}

fn trends_scene(s: &mut State, range: Range) {
    synced(s);
    s.page = Page::Trends;
    s.trends.range = range;
    s.trends.page = Some(Arc::new(fixture::trends(range)));
}

fn activity_scene(s: &mut State, window: Range) {
    synced(s);
    s.page = Page::Activity;
    s.activity.window = window;
    s.activity.page = Some(Arc::new(fixture::activity()));
}

fn wackchatter_scene(s: &mut State) {
    synced(s);
    s.page = Page::WackChatter;
    s.wackchatter.range = Range::All;
    let (lib, page) = fixture::wackchatter();
    s.wackchatter.library = Some(Arc::new(lib));
    s.wackchatter.range_snap = Some(Arc::new(page));
    s.wackchatter.library_stamp = 1;
}

/// The fixture's second character's card, opened from the page.
fn character_scene(s: &mut State, range: Range, tweak: fn(&mut state::CharacterUi)) {
    wackchatter_scene(s);
    s.wackchatter.range = range;
    let card = fixture::character_card_for(1, range);
    s.open_character(card.character.clone());
    if let Some(ui) = s.wackchatter.card.as_mut() {
        tweak(ui);
    }
    s.wackchatter.snap = Some(Arc::new(card));
}

/// The portraits of the library on this machine.
fn live_portraits(s: &mut State) {
    let Some(lib) = s.wackchatter.library.clone() else { return };
    let Some(root) = tt_core::wackchatter::current_library_path(&service::home()) else { return };
    for ch in &lib.characters {
        if let Ok((w, h, rgba)) = tt_core::wackchatter::portrait_rgba(&root, &ch.id, 464, 696) {
            let key = (lib.id.clone(), ch.id.clone(), ch.portrait_version);
            s.wackchatter.portraits.insert(key, rune::Pixels::from_rgba(w, h, rgba));
        }
    }
}

type SettingsPages = (
    tt_core::pages::model_names::NamesPage,
    tt_core::pages::project_folders::FoldersPage,
    tt_core::pages::sources::SourcesPage,
);

fn settings_scene(s: &mut State, (names, folders, sources): SettingsPages) {
    synced(s);
    s.page = Page::Settings;
    s.settings.names = Some(Arc::new(names));
    s.settings.folders = Some(Arc::new(folders));
    s.settings.sources = Some(Arc::new(sources));
}

fn live_settings_scene(s: &mut State) {
    if let Some(pages) = fixture::live_settings() {
        settings_scene(s, pages);
    }
}

fn wackcode_scene(s: &mut State, focus: Option<&str>, open_first: bool) {
    synced(s);
    s.page = Page::WackCode;
    s.wackcode.range = Range::All;
    s.wackcode.focus = focus.map(str::to_string);
    let page = fixture::wackcode();
    if open_first
        && let Some(c) = page.chat_rows.first()
    {
        s.wackcode.open.insert(c.session_id.clone());
        s.wackcode.calls.insert(c.session_id.clone(), Ok(fixture::wackcode_calls_for(c)));
    }
    s.wackcode.page = Some(Arc::new(page));
}

fn projects_scene(s: &mut State, range: Range) {
    synced(s);
    s.page = Page::Projects;
    s.projects.range = range;
    s.projects.page = Some(Arc::new(fixture::projects(range)));
}

fn project_card_scene(s: &mut State, project: &str, range: Range, tweak: fn(&mut state::ProjectCardUi)) {
    projects_scene(s, range);
    let card = fixture::project_card_for(project, range);
    s.open_project(card.project.clone());
    if let Some(ui) = s.projects.card.as_mut() {
        ui.range = range;
        tweak(ui);
    }
    s.projects.snap = Some(state::ProjectSnap { project: card.project.clone(), range, card: Some(Arc::new(card)) });
}

fn family_card_scene(s: &mut State, range: Range) {
    synced(s);
    let page = fixture::families(range);
    let card = fixture::family_card_for(range);
    s.page = Page::Families;
    s.families.page = Some(Arc::new(page));
    s.families.card = Some(state::FamilyCardUi {
        family: card.family.clone(),
        range,
        handovers: true,
        running_total: true,
        rolling: false,
        hover: None,
        project_sort: state::FamilyProjectSort::Tokens,
        search: rune::TextEdit::default(),
        handover_date: rune::TextEdit::default(),
        handover_edit: None,
    });
    s.families.snap = Some(state::FamilyCardSnap { family: card.family.clone(), range, card: Some(Arc::new(card)) });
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
    use crate::service::Command;
    use rune::{Env, Runtime};

    fn overview_runtime(size: (f32, f32)) -> Runtime<State> {
        let mut s = State::new(Arc::new(Shared::default()));
        s.overview = Some(Arc::new(fixture::overview(Range::All)));
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(s, view, size, env);
        rt.frame(0.0);
        rt
    }

    fn runtime() -> Runtime<State> {
        overview_runtime((1240.0, 820.0))
    }

    fn rect_of(rt: &Runtime<State>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} is not on screen"))
            .rect
    }

    #[test]
    fn the_overview_chart_fills_the_window_like_tt1s() {
        let rt = runtime();
        let plot = rect_of(&rt, "chart/plot");
        assert!(plot[3] >= 276.0, "the default window's chart is a useful size: {plot:?}");
        let lower = rect_of(&rt, "overview/lower");
        assert!(lower[1] + lower[3] <= 820.5, "the overview fits one window: {lower:?}");

        // Extra window height goes to the daily columns, as TT1's flexed chart did.
        let tall = overview_runtime((1240.0, 1100.0));
        let tall_plot = rect_of(&tall, "chart/plot");
        assert!(
            (tall_plot[3] - plot[3] - 280.0).abs() <= 1.0,
            "extra height goes to the chart: {plot:?} -> {tall_plot:?}"
        );

        // TT1's chart at this window is a little over 400 pt tall; TT2's must
        // not dwarf it.
        let big = overview_runtime((1568.0, 976.0));
        let big_plot = rect_of(&big, "chart/plot");
        assert!(big_plot[3] >= 400.0, "the chart matches TT1's scale: {big_plot:?}");
    }

    #[test]
    fn the_harness_list_folds_within_the_rings_height() {
        let mut s = State::new(Arc::new(Shared::default()));
        let mut page = fixture::overview(Range::All);
        for (i, source) in ["devin", "wackchatter", "opencode", "vibe"].into_iter().enumerate() {
            let share = 0.002 * (i + 1) as f64;
            page.sources.push(tt_core::pages::overview::SourceShare { source: source.into(), tokens: 1, share });
        }
        s.overview = Some(Arc::new(page));
        let mut rt = Runtime::new(s, view, (1240.0, 820.0), Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        assert!(rt.find("share/others").is_some(), "nine harnesses fold the smallest into one row");
        assert!(rt.find("share/vibe").is_none(), "the folded harness gets no row of its own");
        let harnesses = rect_of(&rt, "section/harnesses");
        assert!(harnesses[3] <= 200.0, "the section stays bounded by the ring: {harnesses:?}");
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

    /// The two model names in the header, logos and all, shorten before the
    /// ranges are pushed past the page's edge.
    #[test]
    fn the_models_header_keeps_its_ranges_in_the_window() {
        for width in [1240.0, 940.0] {
            let mut s = State::new(Arc::new(Shared::default()));
            s.page = Page::Models;
            let mut page = fixture::models(Range::All);
            page.rows[0].model = "a-model-with-quite-a-long-name-of-its-own".into();
            s.models.page = Some(Arc::new(page));
            let mut rt = Runtime::new(s, view, (width, 820.0), Env { system_dark: true, scale: 1.0 });
            rt.frame(0.0);
            for word in ["models/range/all", "models/measure/calls", "models/show/closed"] {
                let [x, _, w, _] = rect_of(&rt, word);
                assert!(x + w <= width - theme::GUTTER + 1.0, "{word}: {} at {width}", x + w);
            }
        }
    }

    /// Open or closed narrows everything on the page from the snapshot it
    /// already has, and all puts it back.
    #[test]
    fn the_weights_switch_narrows_the_whole_page() {
        use tt_core::weights::Weights;
        let mut rt = models_runtime();
        let page = fixture::models(Range::All);
        let says = |rt: &Runtime<State>, what: &str| rt.elements().iter().any(|e| !e.exiting && e.text.as_deref().is_some_and(|t| t.contains(what)));
        let caption = |show: Option<Weights>, label: &str| {
            format!("{} {label} · {} calls", page.rows_in(show).count(), format::grouped(page.group(show).calls))
        };
        assert!(says(&rt, &caption(None, "models")));
        assert!(rt.find("share/claude-opus-5-5").is_some() && rt.find("share/kimi-k3").is_none());

        click(&mut rt, "models/show/open");
        settle(&mut rt);
        assert_eq!(rt.state.models.show, Some(Weights::Open));
        assert!(says(&rt, &caption(Some(Weights::Open), "open models")));
        assert!(rt.find("share/claude-opus-5-5").is_none() && rt.find("models/row/claude-opus-5-5").is_none());
        assert!(rt.find("share/deepseek-v4-pro").is_some() && rt.find("share/kimi-k3").is_some());
        assert!(rt.find("models/row/qwen-4-coder").is_none(), "nobody knows, so it is in all only");
        // The leaderboard is the open models' own.
        assert!(rt.find("feed/2026-12-15/group/gpt-6.3-astra/line").is_none());
        // Nothing polls here, so the count is landed by hand.
        assert!(rt.state.counter.is_some(), "the figures count to their new values");
        rt.update(|s, _| s.counter = None);
        let figures = rt.state.figures();
        assert_eq!(figures["stat/cost"], page.open.cost_usd.unwrap());
        assert_eq!(figures["stat/avg"], (page.open.tokens / page.open.active_days) as f64);

        click(&mut rt, "models/show/closed");
        settle(&mut rt);
        assert!(rt.find("models/row/claude-opus-5-5").is_some());

        click(&mut rt, "models/show/all");
        settle(&mut rt);
        assert!(says(&rt, &caption(None, "models")));
        assert!(rt.find("share/claude-opus-5-5").is_some() && rt.find("models/row/qwen-4-coder").is_some());
    }

    #[test]
    fn remember_range_and_measure_clicks_through_the_page_controls() {
        let dir = std::env::temp_dir().join(format!("tokentrail-ui-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("prefs.json");
        let mut s = State::with_prefs(Arc::new(Shared::default()), rune::prefs::Prefs::at(&path));
        s.page = Page::Models;
        s.models.page = Some(Arc::new(fixture::models(Range::All)));
        let mut rt = Runtime::new(s, view, (1240.0, 820.0), Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);

        click(&mut rt, "models/range/30d");
        click(&mut rt, "models/measure/cost");
        drop(rt);

        let s = State::with_prefs(Arc::new(Shared::default()), rune::prefs::Prefs::at(&path));
        assert_eq!(s.models.range, Range::D30);
        assert_eq!(s.models.measure, Measure::Cost);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn families_runtime(card: bool) -> Runtime<State> {
        let mut s = State::new(Arc::new(Shared::default()));
        s.page = Page::Families;
        s.families.page = Some(Arc::new(fixture::families(Range::All)));
        if card {
            let card = fixture::family_card_for(Range::All);
            s.families.card = Some(state::FamilyCardUi {
                family: card.family.clone(),
                range: Range::All,
                handovers: true,
                running_total: true,
                rolling: false,
                hover: None,
                project_sort: state::FamilyProjectSort::Tokens,
                search: rune::TextEdit::default(),
                handover_date: rune::TextEdit::default(),
                handover_edit: None,
            });
            s.families.snap = Some(state::FamilyCardSnap { family: card.family.clone(), range: Range::All, card: Some(Arc::new(card)) });
        }
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(s, view, (1240.0, 820.0), env);
        rt.frame(0.0);
        rt
    }

    fn click_in_view(rt: &mut Runtime<State>, key: &str) {
        for _ in 0..24 {
            if let Some((x, y)) = rt.find(key)
                && y > 100.0
                && y < 720.0
            {
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                for _ in 0..3 {
                    rt.frame(1.0 / 60.0);
                }
                return;
            }
            rt.wheel_xy(620.0, 400.0, 0.0, -100.0);
            rt.frame(1.0 / 60.0);
        }
        panic!("{key} never came into view");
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

    /// The header's lit bar is one piece: changing pages glides it from the
    /// old nav word to the new one instead of fading two bars in place.
    #[test]
    fn the_nav_bar_glides_between_header_words() {
        let mut s = State::new(Arc::new(Shared::default()));
        s.overview = Some(Arc::new(fixture::overview(Range::All)));
        s.models.page = Some(Arc::new(fixture::models(Range::All)));
        let mut rt = Runtime::new(s, view, (1240.0, 820.0), Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        let bar = |rt: &Runtime<State>| rt.presented("nav/bar").expect("the bar is drawn").0;
        let word = |rt: &Runtime<State>, key: &str| rt.presented(key).unwrap_or_else(|| panic!("{key} is drawn")).0;
        let under = |bar: [f32; 4], word: [f32; 4]| {
            (bar[0] - (word[0] + 8.0)).abs() < 0.5
                && (bar[0] + bar[2] - (word[0] + word[2] - 8.0)).abs() < 0.5
                && (bar[1] + bar[3] - (word[1] + word[3])).abs() < 0.5
        };

        let overview = word(&rt, "nav/overview");
        let start = bar(&rt);
        assert!(under(start, overview), "the first frame has the bar under overview: {start:?} vs {overview:?}");

        let (cx, cy) = rt.find("nav/models").expect("models is in the header");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        let mid = bar(&rt);
        let models = word(&rt, "nav/models");
        let target = models[0] + 8.0;
        assert!(
            mid[0] > start[0] + 0.5 && mid[0] < target - 0.5,
            "the bar is partway to models: start {start:?}, mid {mid:?}, target {target}"
        );
        settle(&mut rt);
        let end = bar(&rt);
        let models = word(&rt, "nav/models");
        assert!(under(end, models), "the bar lands under models: {end:?} vs {models:?}");

        // Settings sits at the other end of the header, over the same bar.
        let (sx, sy) = rt.find("nav/settings").expect("settings is in the header");
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        settle(&mut rt);
        let end = bar(&rt);
        let settings = word(&rt, "nav/settings");
        assert!(under(end, settings), "the bar lands under settings: {end:?} vs {settings:?}");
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
        assert!((rt.state.offset.get() as f64 - scrolled).abs() < 1.0, "and the state saw where to");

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

    /// The models nav word opens the list at its top, as TT1's did, while
    /// "← all models" keeps the list where it was scrolled.
    #[test]
    fn the_nav_word_starts_the_list_at_the_top_but_the_back_link_keeps_its_place() {
        let mut rt = models_runtime();
        let scroll_list = |rt: &mut Runtime<State>| {
            let (x, y) = rt.find("models/head").unwrap();
            for _ in 0..12 {
                rt.wheel_xy(x, y, 0.0, -120.0);
                rt.frame(1.0 / 60.0);
            }
            settle(rt);
            rt.scroll_offset_f64("page/models").unwrap().1
        };
        let open_card = |rt: &mut Runtime<State>| {
            click(rt, "models/row/claude-opus-4-6");
            rt.update(|s, _| {
                s.models.snap = Some(state::CardSnap {
                    model: "claude-opus-4-6".into(),
                    range: Range::All,
                    card: Some(Arc::new(fixture::model_card_for(Range::All))),
                })
            });
            settle(rt);
        };

        // From a card, the nav word: back to the list, at its top.
        let scrolled = scroll_list(&mut rt);
        assert!(scrolled > 400.0, "the list scrolled ({scrolled})");
        open_card(&mut rt);
        click(&mut rt, "nav/models");
        settle(&mut rt);
        assert!(rt.state.models.card.is_none(), "the nav word closed the card");
        assert!(rt.state.history.is_empty());
        let at_nav = rt.scroll_offset_f64("page/models").unwrap().1;
        assert_eq!(at_nav, 0.0, "the nav word opens the list at its top, not {at_nav}");

        // The back link, by contrast: the list is as it was scrolled.
        let scrolled = scroll_list(&mut rt);
        assert!(scrolled > 400.0, "the list scrolled ({scrolled})");
        open_card(&mut rt);
        click(&mut rt, "card/back");
        settle(&mut rt);
        assert!(rt.state.models.card.is_none());
        let at_back = rt.scroll_offset_f64("page/models").unwrap().1;
        assert!((at_back - scrolled).abs() < 1.0, "the back link keeps the list at {scrolled}, not {at_back}");
    }

    /// Leaving a card for another page, then coming back, shows the list at
    /// its top with no card open — the same as clicking that page's own word.
    #[test]
    fn leaving_a_card_for_another_page_comes_back_to_the_list_at_the_top() {
        let leave_and_return = |rt: &mut Runtime<State>, page: Page, list_key: &str| {
            click(rt, "nav/activity");
            settle(rt);
            assert_eq!(rt.state.page, Page::Activity);
            click(rt, &format!("nav/{}", page.label()));
            settle(rt);
            assert_eq!(rt.state.page, page);
            assert_eq!(rt.state.place(), state::Place::Page(page), "coming back shows the list");
            assert!(rt.state.history.is_empty());
            let at = rt.scroll_offset_f64(list_key).unwrap().1;
            assert_eq!(at, 0.0, "the list opens at its top, not {at}");
        };

        let mut rt = models_runtime();
        let (x, y) = rt.find("models/head").unwrap();
        for _ in 0..12 {
            rt.wheel_xy(x, y, 0.0, -120.0);
            rt.frame(1.0 / 60.0);
        }
        settle(&mut rt);
        let scrolled = rt.scroll_offset_f64("page/models").unwrap().1;
        assert!(scrolled > 400.0, "the list scrolled ({scrolled})");
        click(&mut rt, "models/row/claude-opus-4-6");
        rt.update(|s, _| {
            s.models.snap = Some(state::CardSnap {
                model: "claude-opus-4-6".into(),
                range: Range::All,
                card: Some(Arc::new(fixture::model_card_for(Range::All))),
            })
        });
        settle(&mut rt);
        assert!(rt.state.models.card.is_some());
        leave_and_return(&mut rt, Page::Models, "page/models");
        assert!(rt.state.models.card.is_none(), "the model card stayed closed");

        let mut rt = families_runtime(false);
        scroll_down(&mut rt, 8);
        let card = fixture::family_card_for(Range::All);
        rt.update(move |s, _| {
            s.open_family(card.family.clone());
            state::land_family_card(s, (card.family.clone(), Range::All, Ok(Some(card))));
        });
        settle(&mut rt);
        assert!(rt.state.families.card.is_some());
        leave_and_return(&mut rt, Page::Families, "page/families");
        assert!(rt.state.families.card.is_none(), "the family card stayed closed");

        let mut rt = projects_runtime();
        scroll_down(&mut rt, 8);
        open_project_card(&mut rt, TT);
        assert!(rt.state.projects.card.is_some());
        leave_and_return(&mut rt, Page::Projects, "page/projects");
        assert!(rt.state.projects.card.is_none(), "the project card stayed closed");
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
        let page = fixture::models(Range::All);
        let top = crate::pages::models::sorted(&page, Measure::Tokens, None);
        for i in [0usize, 5] {
            let model = top[i].model.clone();
            let (x, y) = rt.find(&format!("share/{model}")).expect("a top-six bar");
            rt.pointer_move(x, y);
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.state.models.share_hover.as_deref(), Some(model.as_str()));
            assert!(rt.find(&format!("share/{model}/tip")).is_some(), "the exact figure shows");
            let track = rect_of(&rt, &format!("share/{model}/track"));
            let tip = rect_of(&rt, &format!("share/{model}/tip"));
            let (track_mid, tip_mid) = (track[0] + track[2] / 2.0, tip[0] + tip[2] / 2.0);
            assert!(
                (track_mid - tip_mid).abs() < 0.5,
                "the tooltip is centred over the track, wherever the fill ends: track {track:?}, tip {tip:?}"
            );
            rt.pointer_move(600.0, 760.0);
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.state.models.share_hover, None);
            assert!(rt.find(&format!("share/{model}/tip")).is_none());
        }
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

    const TT: &str = "/Users/me/Documents/GitHub/TokenTrail";
    const RUNE: &str = "/Users/me/dev/rune-playground";

    fn projects_runtime() -> Runtime<State> {
        let mut s = State::new(Arc::new(Shared::default()));
        s.page = Page::Projects;
        s.projects.page = Some(Arc::new(fixture::projects(Range::All)));
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(s, view, (1240.0, 820.0), env);
        rt.frame(0.0);
        rt
    }

    fn open_project_card(rt: &mut Runtime<State>, project: &str) {
        let card = fixture::project_card_for(project, Range::All);
        rt.update(move |s, _| {
            s.open_project(card.project.clone());
            // An identical card already here lands nothing; it shows as it is.
            state::land_project_card(s, (card.project.clone(), Range::All, Ok(Some(card))));
        });
        settle(rt);
    }

    fn scroll_down(rt: &mut Runtime<State>, steps: usize) {
        for _ in 0..steps {
            rt.wheel_xy(620.0, 400.0, 0.0, -120.0);
            rt.frame(1.0 / 60.0);
        }
        settle(rt);
    }

    fn trends_runtime() -> Runtime<State> {
        let mut s = State::new(Arc::new(Shared::default()));
        s.page = Page::Trends;
        s.trends.page = Some(Arc::new(fixture::trends(Range::All)));
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(s, view, (1240.0, 820.0), env);
        rt.frame(0.0);
        rt
    }

    fn hover(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
    }

    /// The range asks for a new snapshot; the ridgeline's switches never
    /// do, since the snapshot holds both lines and both orders.
    #[test]
    fn trends_switches_stay_in_the_view_and_a_new_range_lands() {
        let mut rt = trends_runtime();
        let page = Arc::clone(rt.state.trends.page.as_ref().unwrap());
        click(&mut rt, "trends/range/90d");
        assert_eq!(rt.state.trends.range, Range::D90);
        scroll_down(&mut rt, 4);
        assert!(rt.find("ridge/name/claude-opus-5-5").is_some(), "model names open their cards");
        click(&mut rt, "ridge/harnesses");
        click(&mut rt, "ridge/tokens");
        assert_eq!((rt.state.trends.mode, rt.state.trends.order), (state::RidgeMode::Harnesses, state::RidgeOrder::Tokens));
        assert!(rt.find("ridge/name/claude-opus-5-5").is_none(), "harness names lead nowhere");
        assert!(Arc::ptr_eq(&page, rt.state.trends.page.as_ref().unwrap()), "no snapshot was asked for");

        rt.update(|s, _| s.trends.bucket = Some(2));
        assert!(state::land_trends(&mut rt.state, Ok(fixture::trends(Range::D90))), "the new range lands");
        assert_eq!(rt.state.trends.bucket, None, "and lets go of the old range's month");
        assert!(!state::land_trends(&mut rt.state, Ok(fixture::trends(Range::D90))), "an identical one lands nothing");
    }

    /// A seat run lights its model and says when it held the seat; a press
    /// opens the model's card, and Back comes to Trends where it was.
    #[test]
    fn a_seat_run_opens_its_model_and_back_returns_to_trends() {
        let mut rt = trends_runtime();
        scroll_down(&mut rt, 1);
        let offset = rt.state.offset.get();
        assert!(offset > 50.0, "the page scrolled ({offset})");
        let runs = &rt.state.trends.page.as_ref().unwrap().seats[0].runs;
        let (j, model) = (runs.len() - 1, runs.last().unwrap().model.clone());
        let key = format!("seats/run/0/{j}");
        hover(&mut rt, &key);
        assert_eq!(rt.state.trends.seat, Some((0, j)));
        assert!(rt.find("seats/tip").is_some(), "the run's tooltip opens");
        click(&mut rt, &key);
        assert_eq!(rt.state.place(), state::Place::Model { model, range: Range::All });
        assert_eq!(rt.state.trends.seat, None);
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        settle(&mut rt);
        assert_eq!(rt.state.place(), state::Place::Page(Page::Trends));
        let back = rt.scroll_offset_f64(&state::scroll_key(&rt.state)).unwrap().1;
        assert!((back - offset as f64).abs() < 1.0, "back at {offset}, not {back}");
    }

    #[test]
    fn the_ridgeline_and_the_months_answer_the_pointer() {
        let mut rt = trends_runtime();
        scroll_down(&mut rt, 5);
        hover(&mut rt, "ridge/hover");
        let j = rt.state.trends.ridge.expect("a sample is under the pointer");
        assert!(rt.find("ridge/chip").is_some(), "its date shows");
        let page = Arc::clone(rt.state.trends.page.as_ref().unwrap());
        let lit = page.ridge.models.iter().filter(|r| r.shares[j] > 0.004).count();
        assert!(lit > 0 && (0..12).filter(|r| rt.find(&format!("ridge/dot/{r}")).is_some()).count() == lit, "a dot on every line there");

        scroll_down(&mut rt, 8);
        let best = page.best.unwrap();
        hover(&mut rt, &format!("months/col/{}", page.buckets[best].first));
        assert_eq!(rt.state.trends.ridge, None, "leaving the ridgeline let it go");
        assert_eq!(rt.state.trends.bucket, Some(best));
        assert!(rt.find("months/tip").is_some(), "the month's tooltip opens");
    }

    #[test]
    fn trends_count_their_figures_up_as_they_arrive() {
        let mut s = State::new(Arc::new(Shared::default()));
        let page = fixture::trends(Range::All);
        let best = page.buckets[page.best.unwrap()].tokens as f64;
        s.trends.page = Some(Arc::new(page));
        let at = |s: &mut State, t: f64| state::poll(s, t, &mut rune::Tx::at(t));
        let mut tx = rune::Tx::at(0.0);
        s.go(Page::Trends, &mut tx);
        assert!(at(&mut s, 1.0));
        assert_eq!(s.counted("trends/best", best), 0.0, "from zero");
        assert_eq!(s.counted("trends/holders", 4.0), 0.0);
        assert!(at(&mut s, 1.0 + state::ARRIVE_SECS));
        assert_eq!(s.counted("trends/best", best), best);
        assert!(!at(&mut s, 2.5), "then rests");
    }

    /// Back goes where the user came from: a project card opened off a
    /// model card goes back to that card, scrolled as it was, then to the
    /// list; "← all projects" and the nav word start the history over.
    #[test]
    fn back_returns_through_model_and_project_cards() {
        let mut rt = models_runtime();
        let card = fixture::model_card_for(Range::All);
        let landed = card.clone();
        rt.update(move |s, _| {
            s.open_card(landed.model.clone());
            state::land_card(s, (landed.model.clone(), Range::All, Ok(Some(landed))));
        });
        settle(&mut rt);
        let (x, y) = rt.find("card/head").unwrap();
        for _ in 0..6 {
            rt.wheel_xy(x, y, 0.0, -120.0);
            rt.frame(1.0 / 60.0);
        }
        settle(&mut rt);
        let scrolled = rt.scroll_offset_f64(&state::scroll_key(&rt.state)).unwrap().1;
        assert!(scrolled > 200.0, "the card scrolled ({scrolled})");

        // A project line on the model card opens that project's card.
        rt.click_by_role("button", TT);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.place(), state::Place::Project { project: TT.into(), range: Range::All });
        assert_eq!(rt.state.history.len(), 2, "the list, then the model card");

        // Back: the model card, where it was.
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        settle(&mut rt);
        assert_eq!(rt.state.place(), state::Place::Model { model: card.model.clone(), range: Range::All });
        assert!(rt.state.projects.card.is_none(), "leaving the project card closed it");
        let back = rt.scroll_offset_f64(&state::scroll_key(&rt.state)).unwrap().1;
        assert!((back - scrolled).abs() < 1.0, "back at {scrolled}, not {back}");
        // The mouse's back button: the list.
        rt.button_down(600.0, 400.0, rune::PointerButton::Back);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.place(), state::Place::Page(Page::Models));
        assert!(rt.state.history.is_empty());

        // "← all projects" goes to the list, scrolled as it was, and forgets
        // the way here.
        open_project_card(&mut rt, TT);
        assert_eq!(rt.state.history.len(), 1);
        click(&mut rt, "pcard/back");
        assert_eq!(rt.state.place(), state::Place::Page(Page::Projects));
        assert!(rt.state.history.is_empty());
        // The nav word too goes to the list and forgets the way, at the top.
        open_project_card(&mut rt, TT);
        click(&mut rt, "nav/projects");
        assert_eq!(rt.state.place(), state::Place::Page(Page::Projects));
        assert!(rt.state.history.is_empty());
    }

    #[test]
    fn a_project_row_opens_its_card_and_its_models_open_theirs() {
        let mut rt = projects_runtime();
        click(&mut rt, &format!("projects/row/{TT}"));
        assert_eq!(rt.state.place(), state::Place::Project { project: TT.into(), range: Range::All });
        open_project_card(&mut rt, TT);
        scroll_down(&mut rt, 8);
        click(&mut rt, "pcard/model/claude-opus-5-5");
        assert_eq!(rt.state.place(), state::Place::Model { model: "claude-opus-5-5".into(), range: Range::All });
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.place(), state::Place::Project { project: TT.into(), range: Range::All });
    }

    /// A pin answers in the click's frame: the dot fills, a command goes to
    /// the service, and the overlay goes once a snapshot shows the write.
    #[test]
    fn pinning_a_colour_shows_at_once_and_queues_its_write() {
        let mut rt = projects_runtime();
        scroll_down(&mut rt, 6);
        let dot = format!("projects/row/{RUNE}/dot");
        click(&mut rt, &dot);
        assert_eq!(rt.state.projects.picking.as_deref(), Some(RUNE), "the dot opened the swatches");
        assert!(rt.state.projects.card.is_none(), "and not the row's card");
        click(&mut rt, &format!("projects/row/{RUNE}/swatch/magenta"));
        assert_eq!(rt.state.projects.picking, None);
        assert_eq!(
            rt.state.shared.queued(),
            vec![service::Command::PinProjectColor { project: RUNE.into(), color: Some("#ff1f6f".into()) }]
        );
        let page = Arc::clone(rt.state.projects.page.as_ref().unwrap());
        let i = page.rows.iter().position(|r| r.project == RUNE).unwrap();
        let paints = pages::projects::Paints::new(&page, &rt.state.projects);
        assert_eq!(paints.color(&page, i), rune::Color::srgb(0xff1f6f), "the new colour shows before the write");
        // Back to auto, then a snapshot that saw both writes drops the overlay.
        click(&mut rt, &dot);
        click(&mut rt, &format!("projects/row/{RUNE}/swatch/auto"));
        assert_eq!(rt.state.shared.queued().len(), 2);
        assert!(!rt.state.projects.settle_pending(1), "the second write is still on its way");
        assert!(rt.state.projects.settle_pending(2));
        assert!(rt.state.projects.pending_pins.is_empty());
    }

    #[test]
    fn a_cards_stack_edits_queue_and_its_path_copies_and_reveals() {
        let mut rt = projects_runtime();
        open_project_card(&mut rt, RUNE);
        click(&mut rt, "pcard/edit");
        assert!(rt.state.projects.card.as_ref().unwrap().editing);
        click(&mut rt, "pcard/suggest/python");
        let want = vec!["rust".to_string(), "rune".into(), "python".into()];
        assert_eq!(rt.state.shared.queued(), vec![service::Command::SetProjectStack { project: RUNE.into(), stack: want }]);
        assert!(rt.find("pcard/tag/python").is_some(), "the tag shows at once");
        click(&mut rt, "pcard/tag/rust");
        assert_eq!(
            rt.state.shared.queued().last(),
            Some(&service::Command::SetProjectStack { project: RUNE.into(), stack: vec!["rune".into(), "python".into()] })
        );
        click(&mut rt, "pcard/copy");
        assert_eq!(rt.state.projects.card.as_ref().unwrap().copied.as_deref(), Some(RUNE));
        click(&mut rt, "pcard/reveal");
        assert_eq!(rt.take_path_requests().len(), 1);
    }

    /// The stack filter narrows the chart and the table, search the table
    /// alone, and a header sorts: none of them asks for a snapshot.
    #[test]
    fn filters_search_and_sorting_stay_in_the_view() {
        let mut rt = projects_runtime();
        let page = Arc::clone(rt.state.projects.page.as_ref().unwrap());
        let all_cols = page.columns().len();
        click(&mut rt, "projects/stack/rust");
        assert_eq!(rt.state.projects.stack.as_deref(), Some("rust"));
        assert!(rt.state.counter.is_some(), "the figures count to the filtered totals");
        assert!(rt.find(&format!("projects/row/{RUNE}")).is_some());
        assert!(rt.find("projects/row//Users/me/Documents/GitHub/WackChatter").is_none(), "untagged projects leave the table");
        let rust: Vec<bool> = page.rows.iter().map(|r| r.stack.iter().any(|t| t == "rust")).collect();
        assert!(page.columns_for(&|r| rust[r]).len() <= all_cols);
        click(&mut rt, "projects/stack/all");
        assert_eq!(rt.state.projects.stack, None);

        rt.update(|s, _| s.projects.search = rune::TextEdit::new("wack"));
        settle(&mut rt);
        assert!(rt.find("projects/row//Users/me/Documents/GitHub/wackcode").is_some());
        assert!(rt.find(&format!("projects/row/{TT}")).is_none());
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.projects.search.text.is_empty(), "Escape clears the search");

        click(&mut rt, "projects/sort/est. cost");
        assert_eq!(rt.state.projects.sort, state::ProjectsSort::Cost);
        assert!(Arc::ptr_eq(&page, rt.state.projects.page.as_ref().unwrap()));
    }

    #[test]
    fn hovering_a_row_lights_its_project_and_the_chart_opens_its_day() {
        let mut rt = projects_runtime();
        let (x, y) = rt.find(&format!("projects/row/{TT}")).unwrap();
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.projects.row_hover.as_deref(), Some(TT));
        let (x, y) = rt.find("pchart/hover").expect("the chart's pointer layer");
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.projects.row_hover, None, "leaving the table lets the chart go");
        assert!(rt.state.projects.hover.is_some());
        assert!(rt.find("pchart/tip").is_some(), "the day's tooltip opens");

        // An identical snapshot lands nothing and keeps the hover.
        let hovered = rt.state.projects.hover;
        assert!(!state::land_projects(&mut rt.state, Ok(fixture::projects(Range::All))));
        assert_eq!(rt.state.projects.hover, hovered);
    }

    #[test]
    fn projects_count_their_figures_up_as_they_arrive() {
        let mut s = State::new(Arc::new(Shared::default()));
        s.projects.page = Some(Arc::new(fixture::projects(Range::All)));
        let at = |s: &mut State, t: f64| state::poll(s, t, &mut rune::Tx::at(t));
        let mut tx = rune::Tx::at(0.0);
        s.go(Page::Projects, &mut tx);
        assert!(at(&mut s, 1.0));
        assert_eq!(s.counted("projects/stat/cost", 500.0), 0.0, "from zero");
        assert!(at(&mut s, 1.0 + state::ARRIVE_SECS));
        assert!(!at(&mut s, 2.5), "then rests");

        // A card arriving counts its own.
        let card = fixture::project_card_for(TT, Range::All);
        s.open_project(TT.into());
        state::land_project_card(&mut s, (TT.into(), Range::All, Ok(Some(card.clone()))));
        state::settle_count(&mut s, true, true, true, None);
        assert!(at(&mut s, 3.0));
        assert_eq!(s.counted("pcard/tokens", card.tokens as f64), 0.0);
        assert!(!state::land_project_card(&mut s, (TT.into(), Range::All, Ok(Some(card)))), "an identical card lands nothing");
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

        let (bar_x, bar_y) = (300.0, 8.0);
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

    /// The brand, the nav and the sync sit on the traffic lights' line, clear
    /// of them, and nothing in the header runs into its neighbour at any width.
    #[test]
    fn the_header_shares_the_traffic_lights_line() {
        let chrome = rune::Chrome { traffic_lights: Some(shell::TRAFFIC_LIGHTS), ..rune::Chrome::DEFAULT };
        let line = shell::TRAFFIC_LIGHTS.1 + rune::Chrome::TRAFFIC_LIGHT / 2.0;
        for width in [940.0, 1199.0, 1200.0, 1240.0] {
            let mut rt = overview_runtime((width, 820.0));
            let plain = rect_of(&rt, "brand")[0];
            assert_eq!(plain, theme::GUTTER, "no lights, so the brand is on the page's edge");
            rt.set_titlebar_inset(chrome.titlebar_inset());
            rt.frame(1.0 / 60.0);
            settle(&mut rt);

            let mid = |r: [f32; 4]| r[1] + r[3] / 2.0;
            let [brand, sync] = ["brand", "sync"].map(|key| rect_of(&rt, key));
            assert!((mid(brand) - line).abs() < 0.5 && (mid(sync) - line).abs() < 0.5, "{brand:?} {sync:?}");
            assert!(brand[0] >= chrome.titlebar_inset() + 12.0, "the brand clears the lights: {brand:?}");

            let words = Page::ALL.map(|page| rect_of(&rt, &format!("nav/{}", page.label())));
            let settings = rect_of(&rt, "nav/settings");
            let mut end = brand[0] + brand[2];
            for r in words.into_iter().chain([sync, settings]) {
                assert!(r[0] >= end - 0.5, "{r:?} starts before {end} at {width}");
                end = r[0] + r[2];
            }
            assert!(end <= width, "settings stays on screen at {width}: {end}");
        }
    }

    /// The pages' heads share one height, which Compare's board is fitted by.
    #[test]
    fn a_page_head_stands_as_tall_as_it_says() {
        for width in [940.0, shell::ROOMY - 1.0, shell::ROOMY, 1667.0] {
            let mut s = State::new(Arc::new(Shared::default()));
            s.page = Page::Activity;
            s.activity.page = Some(Arc::new(fixture::activity()));
            let mut rt = Runtime::new(s, view, (width, 820.0), Env { system_dark: true, scale: 1.0 });
            rt.frame(0.0);
            settle(&mut rt);
            let head = rect_of(&rt, "activity/head")[3];
            let says = shell::page_head_h(width >= shell::ROOMY);
            assert!((head - says).abs() < 1.5, "{head} at {width}, not {says}");
        }
    }

    fn activity_runtime() -> Runtime<State> {
        let mut s = State::new(Arc::new(Shared::default()));
        s.page = Page::Activity;
        s.activity.page = Some(Arc::new(fixture::activity()));
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(s, view, (1240.0, 1155.0), env);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn activity_windows_switch_in_place_and_a_peak_opens_its_card() {
        let mut rt = activity_runtime();
        let page = Arc::clone(rt.state.activity.page.as_ref().unwrap());
        scroll_down(&mut rt, 1);
        let offset = rt.state.offset.get();
        assert!(offset > 20.0, "the page scrolled ({offset})");

        hover(&mut rt, "activity/peak/col/1");
        assert_eq!(rt.state.activity.peak, Some(1));
        click(&mut rt, "activity/range/30d");
        assert_eq!(rt.state.activity.window, Range::D30);
        assert_eq!(rt.state.activity.peak, None, "a window change lets go of the peak");
        assert!(Arc::ptr_eq(&page, rt.state.activity.page.as_ref().unwrap()), "no snapshot was asked for");
        assert_eq!(rt.state.counter.as_ref().map(|c| c.secs), Some(state::CHANGE_SECS));

        let top = page.peaks_for(Range::D30)[0].model.clone();
        click(&mut rt, "activity/peak/col/0");
        assert_eq!(rt.state.place(), state::Place::Model { model: top, range: Range::All });
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        settle(&mut rt);
        assert_eq!(rt.state.place(), state::Place::Page(Page::Activity));
        assert_eq!(rt.state.activity.window, Range::D30, "the window survives the trip");
        let back = rt.scroll_offset_f64(&state::scroll_key(&rt.state)).unwrap().1;
        assert!((back - offset as f64).abs() < 1.0, "back at {offset}, not {back}");
    }

    #[test]
    fn activity_peaks_answer_the_pointer_and_records_stay_quiet() {
        let mut rt = activity_runtime();
        hover(&mut rt, "activity/peak/col/1");
        assert_eq!(rt.state.activity.peak, Some(1));
        assert!(rt.find("activity/peaks/tip").is_some(), "the exact peak figure shows");
        rt.pointer_move(620.0, 140.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.activity.peak, None);
        assert!(rt.find("activity/peaks/tip").is_none());

        scroll_down(&mut rt, 12);
        hover(&mut rt, "activity/record/biggest day");
        assert!(rt.find("activity/record/tip").is_none(), "records have no hover tooltip");
    }

    #[test]
    fn activity_counts_in_and_a_window_switch_counts_from_the_old_window() {
        let mut s = State::new(Arc::new(Shared::default()));
        let page = fixture::activity();
        let current = page.current_streak as f64;
        let all_rank4 = page.peaks_for(Range::All)[4].tokens as f64;
        let d30_rank4 = page.peaks_for(Range::D30)[4].tokens as f64;
        assert_ne!(all_rank4, d30_rank4);
        s.activity.page = Some(Arc::new(page));
        let at = |s: &mut State, t: f64| state::poll(s, t, &mut rune::Tx::at(t));
        let mut tx = rune::Tx::at(0.0);
        s.go(Page::Activity, &mut tx);
        assert!(at(&mut s, 1.0));
        assert_eq!(s.counted("activity/current", current), 0.0, "from zero");
        assert!(at(&mut s, 1.0 + state::ARRIVE_SECS));
        assert_eq!(s.counted("activity/current", current), current);
        assert!(!at(&mut s, 2.5), "then rests");

        s.set_peak_window(Range::D30);
        assert_eq!(s.counter.as_ref().map(|c| c.secs), Some(state::CHANGE_SECS));
        assert_eq!(s.counter.as_ref().unwrap().from["activity/peak/4"], all_rank4);
        assert!(at(&mut s, 3.0));
        assert!(at(&mut s, 3.0 + state::CHANGE_SECS / 2.0));
        let mid = s.counted("activity/peak/4", d30_rank4);
        assert!(mid < all_rank4 && mid > d30_rank4, "counting down from the old window: {mid}");
        assert!(at(&mut s, 3.0 + state::CHANGE_SECS));
        assert_eq!(s.counted("activity/peak/4", d30_rank4), d30_rank4);
        assert!(!at(&mut s, 4.5), "and rests again");

        s.reduce_motion.set(true);
        s.set_peak_window(Range::All);
        assert_eq!(s.counted("activity/peak/4", all_rank4), all_rank4, "Reduce Motion shows it at once");
    }

    #[test]
    fn activity_sync_keeps_the_window_and_hover_and_identical_snapshots_do_nothing() {
        let mut s = State::new(Arc::new(Shared::default()));
        let page = fixture::activity();
        s.page = Page::Activity;
        s.activity.page = Some(Arc::new(page.clone()));
        s.activity.window = Range::D90;
        s.activity.peak = Some(1);

        assert!(!state::land_activity(&mut s, Ok(page.clone())), "an identical snapshot lands nothing");
        let mut moved = page.clone();
        moved.current_streak += 1;
        assert!(state::land_activity(&mut s, Ok(moved)));
        assert_eq!(s.activity.window, Range::D90);
        assert_eq!(s.activity.peak, Some(1));

        let mut fewer = page.clone();
        for w in &mut fewer.peaks {
            if w.window == Range::D90 {
                w.days.clear();
            }
        }
        assert!(state::land_activity(&mut s, Ok(fewer)));
        assert_eq!(s.activity.peak, None, "a peak that is gone lets go");
    }
    #[test]
    fn family_measure_expansion_and_back_stay_put() {
        let mut rt = families_runtime(false);
        let page = Arc::clone(rt.state.families.page.as_ref().unwrap());
        click(&mut rt, "families/measure/cost");
        assert_eq!(rt.state.families.measure, Measure::Cost);
        assert!(Arc::ptr_eq(&page, rt.state.families.page.as_ref().unwrap()), "measure never re-queries");
        click(&mut rt, "families/row/Claude");
        assert!(rt.state.families.open.contains("Claude"));
        assert!(rt.find("families/model/claude-opus-5-5").is_some(), "the model line opened");
        scroll_down(&mut rt, 1);
        click(&mut rt, "families/open/Claude");
        assert!(matches!(rt.state.place(), state::Place::Family { ref family, range: Range::All } if family == "Claude"));
        let card = fixture::family_card_for(Range::All);
        rt.update(move |s, _| {
            state::land_family_card(s, (card.family.clone(), Range::All, Ok(Some(card))));
        });
        settle(&mut rt);
        assert!(rt.find("family-card/daily").is_some());
        click(&mut rt, "family-card/range/30d");
        assert_eq!(rt.state.families.card.as_ref().unwrap().range, Range::D30);
        assert_eq!(rt.state.families.range, Range::D30, "the card shares its range with the list");
        let model = rt
            .state
            .families
            .card_page()
            .unwrap()
            .models
            .iter()
            .min_by_key(|m| m.first_ts.unwrap_or(i64::MAX))
            .unwrap()
            .model
            .clone();
        click_in_view(&mut rt, &format!("family-card/model/{model}"));
        assert!(matches!(rt.state.place(), state::Place::Model { .. }));
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        settle(&mut rt);
        assert_eq!(rt.state.families.card.as_ref().unwrap().range, Range::D30, "back returns to the card as it was");
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        settle(&mut rt);
        assert_eq!(rt.state.place(), state::Place::Page(Page::Families));
        assert_eq!(rt.state.families.measure, Measure::Cost, "the list kept its measure");
        assert!(rt.state.families.open.contains("Claude"), "and its open line");
    }

    #[test]
    fn a_family_card_opens_from_its_name_its_share_and_its_row() {
        for key in [
            "families/open/GPT",
            "families/name/GPT",
            "families/share/seg/GPT",
            "families/share/label/GPT",
            "families/stat/top",
        ] {
            let mut rt = families_runtime(false);
            let want = if key.ends_with("GPT") { "GPT" } else { "Claude" };
            click_in_view(&mut rt, key);
            assert!(
                matches!(rt.state.place(), state::Place::Family { ref family, range: Range::All } if family == want),
                "{key} opens the {want} card"
            );
            assert!(rt.state.families.open.is_empty(), "{key} leaves the rows folded");
        }
        let mut rt = families_runtime(false);
        click_in_view(&mut rt, "families/share/label/more");
        assert_eq!(rt.state.place(), state::Place::Page(Page::Families), "the rest is no one family");
    }

    #[test]
    fn family_layers_search_and_sort_never_re_query() {
        let mut rt = families_runtime(true);
        let page = Arc::clone(rt.state.families.page.as_ref().unwrap());
        let snap = Arc::clone(rt.state.families.snap.as_ref().unwrap().card.as_ref().unwrap());
        click_in_view(&mut rt, "family-card/layer/roll");
        assert!(rt.state.families.card.as_ref().unwrap().rolling);
        click_in_view(&mut rt, "family-card/layer/hand");
        assert!(!rt.state.families.card.as_ref().unwrap().handovers);
        click_in_view(&mut rt, "family-card/sort/by cost");
        assert_eq!(rt.state.families.card.as_ref().unwrap().project_sort, state::FamilyProjectSort::Cost);
        rt.update(|s, _| {
            s.families.card.as_mut().unwrap().search = rune::TextEdit::new("wack");
        });
        assert!(Arc::ptr_eq(&page, rt.state.families.page.as_ref().unwrap()));
        assert!(Arc::ptr_eq(&snap, rt.state.families.snap.as_ref().unwrap().card.as_ref().unwrap()));
    }

    fn arriving_families_runtime(reduced_motion: bool) -> Runtime<State> {
        let mut s = State::new(Arc::new(Shared::default()));
        s.page = Page::Overview;
        s.families.page = Some(Arc::new(fixture::families(Range::All)));
        let mut tx = rune::Tx::at(0.0);
        s.go(Page::Families, &mut tx);
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(s, view, (1440.0, 900.0), env);
        if reduced_motion {
            rt.set_system_reduced_motion(true);
        }
        rt.frame(0.0);
        rt
    }

    fn family_share_widths(rt: &Runtime<State>) -> (f32, usize) {
        let mut sum = 0.0;
        let mut n = 0;
        for e in rt.elements() {
            if e.key.as_deref().is_some_and(|k| k.starts_with("families/share/seg/")) {
                sum += e.rect[2];
                n += 1;
            }
        }
        (sum, n)
    }

    fn poll_once(rt: &mut Runtime<State>, t: f64) {
        state::poll(&mut rt.state, t, &mut rune::Tx::at(t));
        rt.update(|_, _| {});
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn the_family_share_bar_fills_with_its_count_and_morphs_between_measures() {
        let mut rt = arriving_families_runtime(false);
        let bar = rect_of(&rt, "families/share/bar");
        let (start, segs) = family_share_widths(&rt);
        assert!(segs >= 2, "the slices are on screen");
        assert!(start < 0.01, "the bar arrives empty: {start}");

        poll_once(&mut rt, 1.0);
        assert_eq!(rt.state.arrival_progress(), 0.0);
        poll_once(&mut rt, 1.0 + state::ARRIVE_SECS / 3.0);
        let progress = rt.state.arrival_progress();
        assert!(progress > 0.0 && progress < 1.0, "part way through the arrival: {progress}");
        let (mid, _) = family_share_widths(&rt);
        assert!(
            (mid as f64 - bar[2] as f64 * progress).abs() < 1.0,
            "the bar grows with the count: {mid} vs {} × {progress}",
            bar[2]
        );
        poll_once(&mut rt, 1.0 + state::ARRIVE_SECS);
        assert!(rt.state.counter.is_none(), "the arrival lands");
        let (full, _) = family_share_widths(&rt);
        assert!((full - bar[2]).abs() < 1.0, "the bar fills its width: {full} vs {}", bar[2]);
        let claude_tokens = rect_of(&rt, "families/share/seg/Claude")[2];

        click(&mut rt, "families/measure/cost");
        assert_eq!(rt.state.families.measure, Measure::Cost);
        assert_eq!(rt.state.arrival_progress(), 1.0, "a measure switch keeps the bar full");
        let (at_click, _) = family_share_widths(&rt);
        assert!((at_click - bar[2]).abs() < 1.0, "full width when the morph starts: {at_click}");
        poll_once(&mut rt, 10.0);
        poll_once(&mut rt, 10.0 + state::MEASURE_SECS / 2.0);
        let (during, _) = family_share_widths(&rt);
        assert!((during - bar[2]).abs() < 1.0, "the morph keeps the bar full: {during}");
        poll_once(&mut rt, 10.0 + state::MEASURE_SECS);
        assert!(rt.state.counter.is_none(), "the measure count lands");
        let (done, _) = family_share_widths(&rt);
        assert!((done - bar[2]).abs() < 1.0, "and still fills it: {done}");
        let claude_cost = rect_of(&rt, "families/share/seg/Claude")[2];
        assert!(claude_cost > claude_tokens + 1.0, "Claude's slice grows to its cost share: {claude_tokens} -> {claude_cost}");
    }

    #[test]
    fn family_arrival_progress_follows_only_from_zero_counts_and_halts_under_reduce_motion() {
        let mut s = State::new(Arc::new(Shared::default()));
        s.page = Page::Overview;
        s.families.page = Some(Arc::new(fixture::families(Range::All)));
        let mut tx = rune::Tx::at(0.0);
        s.go(Page::Families, &mut tx);
        assert_eq!(s.arrival_progress(), 0.0);
        let at = |s: &mut State, t: f64| state::poll(s, t, &mut rune::Tx::at(t));
        assert!(at(&mut s, 1.0));
        assert_eq!(s.arrival_progress(), 0.0);
        assert!(at(&mut s, 1.0 + state::ARRIVE_SECS / 2.0));
        let mid = s.arrival_progress();
        assert!(mid > 0.0 && mid < 1.0, "mid-arrival: {mid}");
        assert!(at(&mut s, 1.0 + state::ARRIVE_SECS));
        assert_eq!(s.arrival_progress(), 1.0, "once landed");

        s.set_families_measure(Measure::Cost);
        assert_eq!(s.arrival_progress(), 1.0, "a measure switch does not empty the bar");

        s.go(Page::Overview, &mut tx);
        s.reduce_motion.set(true);
        s.go(Page::Families, &mut tx);
        assert_eq!(s.arrival_progress(), 1.0, "Reduce Motion shows the bar whole");
        assert_eq!(s.counted("families/share/Claude", 100.0), 100.0);
    }

    #[test]
    fn reduce_motion_shows_the_family_share_bar_whole_at_once() {
        let rt = arriving_families_runtime(true);
        assert!(rt.state.reduce_motion.get());
        assert_eq!(rt.state.arrival_progress(), 1.0);
        let bar = rect_of(&rt, "families/share/bar");
        let (sum, _) = family_share_widths(&rt);
        assert!((sum - bar[2]).abs() < 1.0, "no growth under Reduce Motion: {sum} vs {}", bar[2]);
    }

    #[test]
    fn a_family_share_segment_shows_a_frosted_tooltip_above_the_bar() {
        let mut rt = families_runtime(false);
        let page = fixture::families(Range::All);
        let claude = page.rows.iter().find(|r| r.family == "Claude").unwrap();
        let says = |rt: &Runtime<State>, what: &str| {
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.text.as_deref().is_some_and(|t| t.contains(what)))
        };
        let inside_bar = |tip: [f32; 4], bar: [f32; 4]| {
            assert!(tip[1] + tip[3] <= bar[1] - 8.0, "sits above the bar: tip {tip:?}, bar {bar:?}");
            assert!(tip[0] >= bar[0] - 1.0 && tip[0] + tip[2] <= bar[0] + bar[2] + 1.0, "stays inside the bar: tip {tip:?}, bar {bar:?}");
        };

        hover(&mut rt, "families/share/seg/Claude");
        assert_eq!(rt.state.families.share_hover.as_deref(), Some("Claude"));
        assert!(rt.find("families/share/tip").is_some(), "the tooltip opens");
        inside_bar(rect_of(&rt, "families/share/tip"), rect_of(&rt, "families/share/bar"));
        assert!(says(&rt, "Claude"));
        assert!(says(&rt, &crate::format::tokens_exact(claude.tokens)));
        assert!(says(&rt, &format!("{} models", claude.models.len())));

        hover(&mut rt, "families/share/seg/more");
        assert_eq!(rt.state.families.share_hover.as_deref(), Some("5 more"));
        inside_bar(rect_of(&rt, "families/share/tip"), rect_of(&rt, "families/share/bar"));
        assert!(says(&rt, "5 more families"));

        rt.pointer_move(620.0, 60.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.families.share_hover, None);
        assert!(rt.find("families/share/tip").is_none());
    }

    /// Hovering the family card's chart only brings in the hover band and
    /// tooltip: its bars keep their place, so their entrance never replays.
    #[test]
    fn hovering_the_family_chart_keeps_its_bars_still() {
        let mut rt = families_runtime(true);
        scroll_down(&mut rt, 1);
        settle(&mut rt);
        assert!(!rt.animating(), "settled before hover");
        let bar = rt
            .elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.starts_with("family-chart/bar/")))
            .expect("a daily bar")
            .key
            .unwrap();
        let before = rt.presented(&bar).expect("the bar is drawn");
        assert!(before.1 > 0.99, "the bars are in: {before:?}");

        hover(&mut rt, "family-chart/hover");
        assert!(rt.state.families.card.as_ref().unwrap().hover.is_some());
        assert!(rt.find("family-chart/tip").is_some(), "the day's tooltip opens");
        let during = rt.presented(&bar).expect("the bar is still drawn");
        assert!((during.0[1] - before.0[1]).abs() < 0.5, "the bar stays put on hover: {before:?} -> {during:?}");
        assert!(during.1 > 0.99, "the bar stays in on hover: {during:?}");

        let (x, _) = rt.find("family-chart/hover").unwrap();
        rt.pointer_move(x, 40.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.families.card.as_ref().unwrap().hover, None);
        let after = rt.presented(&bar).expect("the bar is still drawn");
        assert!((after.0[1] - before.0[1]).abs() < 0.5, "the bar stays put on leave: {before:?} -> {after:?}");
        assert!(after.1 > 0.99, "the bar stays in on leave: {after:?}");
    }

    #[test]
    fn the_family_chart_answers_the_pointer() {
        let mut rt = families_runtime(true);
        scroll_down(&mut rt, 1);
        hover(&mut rt, "family-chart/hover");
        assert!(rt.state.families.card.as_ref().unwrap().hover.is_some());
        assert!(rt.find("family-chart/tip").is_some(), "the day's tooltip opens");
        let before = Arc::clone(rt.state.families.snap.as_ref().unwrap().card.as_ref().unwrap());
        rt.update(|s, _| {
            let mut card = (*before).clone();
            card.tokens += 1;
            state::land_family_card(s, (card.family.clone(), Range::All, Ok(Some(card))));
        });
        assert!(rt.state.families.card.as_ref().unwrap().hover.is_some(), "hover survives a refresh");
    }

    #[test]
    fn the_handover_editor_drafts_add_remove_and_cancel() {
        let mut rt = families_runtime(true);
        click_in_view(&mut rt, "family-card/handovers/edit");
        assert!(
            rt.state
                .families
                .card
                .as_ref()
                .unwrap()
                .handover_edit
                .is_some()
        );
        assert!(rt.find("family-card/handovers/editor").is_some());
        click_in_view(&mut rt, "family-card/handovers/customize");
        assert_eq!(
            rt.state
                .families
                .card
                .as_ref()
                .unwrap()
                .handover_edit
                .as_ref()
                .unwrap()
                .mode,
            state::HandoverEditMode::Manual
        );
        let model = {
            let card = rt.state.families.card_page().unwrap();
            let edit = rt
                .state
                .families
                .card
                .as_ref()
                .unwrap()
                .handover_edit
                .as_ref()
                .unwrap();
            card.model_starts
                .iter()
                .find(|m| !edit.rows.iter().any(|h| h.model == m.model))
                .map(|m| m.model.clone())
                .unwrap()
        };
        click_in_view(&mut rt, &format!("family-card/handovers/add/{model}"));
        assert!(
            rt.state
                .families
                .card
                .as_ref()
                .unwrap()
                .handover_edit
                .as_ref()
                .unwrap()
                .rows
                .iter()
                .any(|h| h.model == model)
        );
        settle(&mut rt);
        click_in_view(&mut rt, &format!("family-card/handovers/remove/{model}"));
        assert!(
            !rt.state
                .families
                .card
                .as_ref()
                .unwrap()
                .handover_edit
                .as_ref()
                .unwrap()
                .rows
                .iter()
                .any(|h| h.model == model)
        );
        click_in_view(&mut rt, "family-card/handovers/cancel");
        assert!(
            rt.state
                .families
                .card
                .as_ref()
                .unwrap()
                .handover_edit
                .is_none()
        );
        assert!(rt.state.shared.queued().is_empty(), "cancel writes nothing");
    }

    #[test]
    fn handover_done_queues_the_manual_list_and_the_draft_survives_range() {
        let mut rt = families_runtime(true);
        click_in_view(&mut rt, "family-card/handovers/edit");
        click_in_view(&mut rt, "family-card/handovers/first-days");
        let rows = rt
            .state
            .families
            .card
            .as_ref()
            .unwrap()
            .handover_edit
            .as_ref()
            .unwrap()
            .rows
            .clone();
        assert!(!rows.is_empty());
        assert!(rt.state.shared.queued().is_empty());

        for _ in 0..10 {
            rt.wheel_xy(620.0, 400.0, 0.0, 500.0);
            rt.frame(1.0 / 60.0);
        }
        click_in_view(&mut rt, "family-card/range/30d");
        let ui = rt.state.families.card.as_ref().unwrap();
        assert_eq!(ui.range, Range::D30);
        assert_eq!(ui.handover_edit.as_ref().unwrap().rows, rows);

        click_in_view(&mut rt, "family-card/handovers/done");
        assert!(
            rt.state
                .families
                .card
                .as_ref()
                .unwrap()
                .handover_edit
                .is_none()
        );
        let queued = rt.state.shared.queued();
        assert_eq!(queued.len(), 1);
        match &queued[0] {
            service::Command::SetFamilyHandovers {
                family,
                custom,
                handovers,
            } => {
                assert_eq!(family, "Claude");
                assert!(*custom);
                let want: Vec<_> = rows
                    .iter()
                    .map(|h| tt_core::store::StoredHandover {
                        model: h.model.clone(),
                        date: h.date.clone(),
                    })
                    .collect();
                assert_eq!(handovers, &want);
            }
            other => panic!("unexpected command {other:?}"),
        }
    }

    #[test]
    fn handover_chart_placement_uses_the_hovered_day() {
        let mut rt = families_runtime(true);
        click_in_view(&mut rt, "family-card/handovers/edit");
        click_in_view(&mut rt, "family-card/handovers/customize");
        settle(&mut rt);
        let model = rt
            .state
            .families
            .card
            .as_ref()
            .unwrap()
            .handover_edit
            .as_ref()
            .unwrap()
            .rows
            .first()
            .unwrap()
            .model
            .clone();
        click_in_view(&mut rt, &format!("family-card/handovers/place/{model}"));
        assert_eq!(
            rt.state
                .families
                .card
                .as_ref()
                .unwrap()
                .handover_edit
                .as_ref()
                .unwrap()
                .pick
                .as_deref(),
            Some(model.as_str())
        );

        for _ in 0..10 {
            rt.wheel_xy(620.0, 400.0, 0.0, 500.0);
            rt.frame(1.0 / 60.0);
        }
        scroll_down(&mut rt, 1);
        hover(&mut rt, "family-chart/hover");
        let k = rt.state.families.card.as_ref().unwrap().hover.unwrap();
        let expected = {
            let card = rt.state.families.card_page().unwrap();
            let edit = rt
                .state
                .families
                .card
                .as_ref()
                .unwrap()
                .handover_edit
                .as_ref()
                .unwrap();
            let cols = card.columns_for(&edit.rows);
            let i = match cols[k] {
                tt_core::pages::Column::Day(i) => i,
                tt_core::pages::Column::Quiet { first, days } => first + days - 1,
            };
            card.days[i].date.clone()
        };
        click(&mut rt, "family-chart/hover");
        let edit = rt
            .state
            .families
            .card
            .as_ref()
            .unwrap()
            .handover_edit
            .as_ref()
            .unwrap();
        assert_eq!(edit.pick, None);
        assert!(edit.dirty);
        assert_eq!(
            edit.rows.iter().find(|h| h.model == model).unwrap().date,
            expected
        );
    }

    #[test]
    fn handover_editor_rows_settle_without_overlapping() {
        let mut rt = families_runtime(true);
        click_in_view(&mut rt, "family-card/handovers/edit");
        click_in_view(&mut rt, "family-card/handovers/first-days");
        settle(&mut rt);
        let mut rows: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|e| {
                e.key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("family-card/handovers/row/"))
            })
            .map(|e| e.rect)
            .collect();
        rows.sort_by(|a, b| a[1].total_cmp(&b[1]));
        assert!(rows.len() > 1, "the editor lists the family's models");
        for pair in rows.windows(2) {
            assert!(
                pair[0][1] + pair[0][3] <= pair[1][1] + 0.5,
                "rows overlap: {:?} then {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn a_family_card_folds_its_quiet_days() {
        let mut rt = families_runtime(true);
        let mut card = fixture::family_card_for(Range::All);
        for d in &mut card.days[20..32] {
            (d.tokens, d.calls, d.cost_usd) = (0, 0, None);
            d.models.clear();
        }
        // The lead changed hands while nothing was used.
        card.handovers[0].date = card.days[25].date.clone();
        let (first, inside) = (card.days[20].date.clone(), card.days[25].date.clone());
        rt.update(move |s, _| {
            state::land_family_card(s, (card.family.clone(), Range::All, Ok(Some(card))));
        });
        settle(&mut rt);
        let quiet = rect_of(&rt, &format!("family-chart/quiet/{first}"));
        let mark = rect_of(&rt, &format!("family-chart/handover/{inside}"));
        assert!(rt.find(&format!("family-chart/bar/{inside}")).is_none(), "a folded day has no column");
        assert!(
            (quiet[0]..=quiet[0] + quiet[2]).contains(&mark[0]),
            "the handover stands on the quiet column: {mark:?} in {quiet:?}"
        );
    }

    #[test]
    fn a_model_card_opens_its_family_and_back_returns() {
        let mut rt = models_runtime();
        let card = fixture::model_card_for(Range::All);
        let family = card.family.to_string();
        rt.update(move |s, _| {
            s.open_card(card.model.clone());
            state::land_card(s, (card.model.clone(), Range::All, Ok(Some(card))));
        });
        settle(&mut rt);
        click(&mut rt, "card/family-link");
        assert!(matches!(rt.state.place(), state::Place::Family { family: ref f, range: Range::All } if f == &family));
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        settle(&mut rt);
        assert!(matches!(rt.state.place(), state::Place::Model { .. }));
    }


    mod compare_page {
        use super::*;
        use crate::state::{CompareLens, CompareSide, RaceMode};
        use tt_core::pages::compare::{
            ComparePage, Matchup, Mileage, MileageKind, ModelChoice, PlaceShare, Places, Race, RaceColumn,
            Side, SideTiming, Speed, Spend,
        };
        use tt_core::pages::ProjectPaint;

        fn side(name: &str, rate: f64) -> Side {
            Side {
                model: name.into(),
                tokens: 2_000_000,
                estimated_tokens: 0,
                calls: 20,
                sessions: 5,
                cost_usd: Some(rate * 2.0),
                priced_tokens: 2_000_000,
                priced_events: 20,
                priced_share: Some(1.0),
                rate_per_mtok: Some(rate),
                tokens_per_call: Some(100_000.0),
                cost_per_call: Some(rate / 10.0),
                input_tokens: 1_000_000,
                cache_read_tokens: 1_000_000,
                cache_served: Some(0.5),
                active_days: 3,
                current_streak: 1,
                longest_streak: 2,
                peak_day: None,
                peak_day_tokens: 0,
                local_hours: (0..24).map(|h| if h == 10 { 100 } else { 0 }).collect(),
                busiest_hour: Some(10),
                timing: SideTiming::default(),
            }
        }

        fn catalog() -> Vec<ModelChoice> {
            vec![
                ModelChoice { model: "model-a".into(), tokens: 3_000_000, calls: 100, active_days: 10, harnesses: 2, cost_usd: Some(12.0) },
                ModelChoice { model: "model-b".into(), tokens: 2_000_000, calls: 80, active_days: 8, harnesses: 1, cost_usd: Some(8.0) },
                ModelChoice { model: "model-c".into(), tokens: 1_000_000, calls: 40, active_days: 5, harnesses: 1, cost_usd: None },
            ]
        }

        fn paired() -> ComparePage {
            ComparePage {
                range: Range::All,
                catalog: catalog(),
                matchup: Some(Matchup {
                    first: side("model-a", 2.0),
                    second: side("model-b", 4.0),
                    mileage: Mileage {
                        spend: Spend::Ten,
                        kind: MileageKind::Paid,
                        first_rate: Some(2.0),
                        second_rate: Some(4.0),
                        first_tokens: Some(5_000_000.0),
                        second_tokens: Some(2_500_000.0),
                        ratio: Some(2.0),
                        leader: Some(0),
                    },
                    race: Race {
                        columns: vec![
                            RaceColumn::Day { date: "2026-12-01".into(), first: 100, second: 50, running_first: 100, running_second: 50 },
                            RaceColumn::Quiet { days: 3, running_first: 100, running_second: 50 },
                            RaceColumn::Day { date: "2026-12-05".into(), first: 25, second: 70, running_first: 125, running_second: 120 },
                        ],
                        first_wins: 1,
                        second_wins: 1,
                        ties: 0,
                        lead_changes: 1,
                        latest_leader: Some(1),
                        biggest_gap: None,
                    },
                    places: Places::default(),
                    speed: Speed::default(),
                    milestones: tt_core::pages::compare::Milestones::default(),
                }),
            }
        }

        fn runtime(page: ComparePage, paired_state: bool) -> Runtime<State> {
            let mut s = State::new(Arc::new(Shared::default()));
            s.page = Page::Compare;
            if paired_state {
                if let Some(m) = &page.matchup {
                    s.compare.first = Some(m.first.model.clone());
                    s.compare.second = Some(m.second.model.clone());
                    s.compare.choosing = None;
                }
            }
            s.compare.page = Some(Arc::new(page));
            let env = Env { system_dark: true, scale: 1.0 };
            let mut rt = Runtime::new(s, view, (1240.0, 820.0), env);
            rt.frame(0.0);
            rt
        }

        /// Each model's label, name and figures stand on its own side's edge,
        /// in windows far wider than a name may grow too.
        #[test]
        fn the_seats_keep_to_their_own_edges() {
            for width in [940.0, 1240.0, 1900.0] {
                let mut s = State::new(Arc::new(Shared::default()));
                s.page = Page::Compare;
                let page = fixture::compare();
                let m = page.matchup.as_ref().unwrap();
                s.compare.first = Some(m.first.model.clone());
                s.compare.second = Some(m.second.model.clone());
                s.compare.choosing = None;
                s.compare.page = Some(Arc::new(page));
                let mut rt = Runtime::new(s, view, (width, 820.0), Env { system_dark: true, scale: 1.0 });
                rt.frame(0.0);
                settle(&mut rt);
                for part in ["label", "name", "meta"] {
                    let first = rect_of(&rt, &format!("compare/seat/First/{part}"));
                    let second = rect_of(&rt, &format!("compare/seat/Second/{part}"));
                    assert!((first[0] - theme::GUTTER).abs() < 1.0, "{part} at {width}: {first:?}");
                    assert!((second[0] + second[2] - (width - theme::GUTTER)).abs() < 1.0, "{part} at {width}: {second:?}");
                }
            }
        }

        #[test]
        fn choosing_both_fills_the_second_seat_and_search_stays_local() {
            let mut rt = runtime(ComparePage { range: Range::All, catalog: catalog(), matchup: None }, false);
            assert!(rt.find("compare/builder").is_some());
            click(&mut rt, "compare/pick/first/model-a");
            settle(&mut rt);
            assert_eq!(rt.state.compare.first.as_deref(), Some("model-a"));
            assert_eq!(rt.state.compare.second, None);
            assert!(rt.state.compare.choosing.is_some());

            click(&mut rt, "compare/pick/second/model-c");
            settle(&mut rt);
            assert_eq!(rt.state.compare.second.as_deref(), Some("model-c"));
            assert!(rt.state.compare.choosing.is_some(), "the chooser waits for its snapshot");

            rt.update(|s, _| s.compare.search_first.text = "deep".into());
            settle(&mut rt);
            assert!(rt.find("compare/pick/first/model-a").is_none());
            assert!(rt.find("compare/pick/second/model-a").is_some(), "the other picker keeps its list");
        }

        #[test]
        fn hovering_a_picker_previews_that_model() {
            let mut rt = runtime(ComparePage { range: Range::All, catalog: catalog(), matchup: None }, false);
            assert!(rt.find("compare/preview").is_some(), "the preview is filled before any hover");
            let (x, y) = rt.find("compare/pick/second/model-b").expect("the second picker has model-b");
            rt.pointer_move(x, y);
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.state.compare.preview.as_deref(), Some("model-b"));
            assert!(rt.find("compare/preview").is_some());
        }

        #[test]
        fn picking_the_other_side_swaps_and_closes_the_chooser() {
            let mut rt = runtime(paired(), true);
            let before = Arc::clone(rt.state.compare.page.as_ref().unwrap());
            click(&mut rt, "compare/seat/First");
            settle(&mut rt);
            assert!(rt.find("compare/builder").is_some());
            click(&mut rt, "compare/pick/first/model-b");
            settle(&mut rt);
            assert_eq!(rt.state.compare.first.as_deref(), Some("model-b"));
            assert_eq!(rt.state.compare.second.as_deref(), Some("model-a"));
            assert!(rt.state.compare.choosing.is_none());
            assert!(Arc::ptr_eq(&before, rt.state.compare.page.as_ref().unwrap()), "a swap needs no query");
            assert!(rt.state.counter.is_none(), "a swap counts nothing");
        }

        #[test]
        fn lens_race_mode_and_swap_are_local_and_the_chart_tooltip_works() {
            let mut rt = runtime(paired(), true);
            click(&mut rt, "compare/lens/rhythm");
            settle(&mut rt);
            assert_eq!(rt.state.compare.lens, CompareLens::Rhythm);
            assert!(rt.state.counter.is_none());
            click(&mut rt, "compare/lens/tape");
            settle(&mut rt);
            click(&mut rt, "compare/mode/running");
            settle(&mut rt);
            assert_eq!(rt.state.compare.mode, RaceMode::Running);
            assert!(rt.state.counter.is_none());
            click(&mut rt, "compare/mode/daily");
            settle(&mut rt);
            let before = Arc::clone(rt.state.compare.page.as_ref().unwrap());
            click(&mut rt, "compare/swap");
            settle(&mut rt);
            assert_eq!(rt.state.compare.first.as_deref(), Some("model-b"));
            assert_eq!(rt.state.compare.second.as_deref(), Some("model-a"));
            assert!(Arc::ptr_eq(&before, rt.state.compare.page.as_ref().unwrap()));
            assert!(rt.state.counter.is_none());

            let (x, y) = rt.find("compare/hover").expect("the race pointer layer");
            rt.pointer_move(x, y);
            rt.frame(1.0 / 60.0);
            assert!(rt.state.compare.hover.is_some());
            assert!(rt.find("compare/tip").is_some());
        }

        #[test]
        fn a_model_link_opens_its_card_and_back_returns_to_the_matchup() {
            let mut rt = runtime(paired(), true);
            rt.update(|s, _| s.compare.range = Range::D90);
            settle(&mut rt);
            click(&mut rt, "compare/model/model-a");
            settle(&mut rt);
            assert!(matches!(rt.state.place(), state::Place::Model { ref model, range: Range::D90 } if model == "model-a"));
            rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
            settle(&mut rt);
            assert_eq!(rt.state.place(), state::Place::Page(Page::Compare));
            assert_eq!(rt.state.compare.first.as_deref(), Some("model-a"));
            assert_eq!(rt.state.compare.second.as_deref(), Some("model-b"));
            assert_eq!(rt.state.compare.range, Range::D90);
        }

        #[test]
        fn a_shared_project_opens_its_card_and_back_returns_to_the_lens() {
            let mut page = paired();
            page.matchup.as_mut().unwrap().places.shared_projects = vec![PlaceShare {
                project: "/w/proj".into(),
                name: "proj".into(),
                first_tokens: 30,
                second_tokens: 70,
                paint: ProjectPaint::default(),
            }];
            let mut rt = runtime(page, true);
            click(&mut rt, "compare/lens/where they meet");
            settle(&mut rt);
            click(&mut rt, "compare/meet//w/proj");
            settle(&mut rt);
            assert!(matches!(rt.state.place(), state::Place::Project { ref project, .. } if project == "/w/proj"));
            rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
            settle(&mut rt);
            assert_eq!(rt.state.place(), state::Place::Page(Page::Compare));
            assert_eq!(rt.state.compare.lens, CompareLens::Meet);
        }

        #[test]
        fn the_real_query_loads_the_catalog_builds_the_board_and_answers_range_and_spend() {
            use std::time::{Duration, Instant};
            use tt_core::models::{Source, UsageEvent};
            use tt_core::store::Store;

            let store = Store::open(std::path::Path::new(":memory:")).unwrap();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64;
            let ev = |id: &str, source: Source, model: &str, tokens: i64| UsageEvent {
                source,
                source_event_id: id.into(),
                ts: now - 86_400_000,
                session_id: Some(format!("s-{id}")),
                project: Some("/w/p".into()),
                provider: None,
                provider_name: None,
                model: Some(model.into()),
                input_tokens: tokens,
                output_tokens: 0,
                reasoning_tokens: None,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cache_write_1h_tokens: None,
                duration_ms: None,
                ttft_ms: None,
                is_subagent: false,
                estimated: false,
                purpose: None,
                outcome: None,
                workspace: None,
                subagent_id: None,
                mode: None,
            };
            store
                .insert_events(&[
                    ev("a", Source::ClaudeCode, "claude-opus-4-6", 1_000),
                    ev("b", Source::Codex, "gpt-5", 500),
                ])
                .unwrap();
            let shared = Arc::new(Shared::default());
            shared.store.set(Arc::new(store)).ok().unwrap();
            let mut s = State::new(Arc::clone(&shared));
            s.page = Page::Compare;
            let env = Env { system_dark: true, scale: 1.0 };
            let mut rt = Runtime::new(s, view, (1240.0, 820.0), env);
            rt.frame(0.0);

            let settle_query = |rt: &mut Runtime<State>, cond: &dyn Fn(&State) -> bool| {
                let until = Instant::now() + Duration::from_secs(5);
                loop {
                    let mut tx = rune::Tx::at(0.0);
                    state::poll(&mut rt.state, 0.0, &mut tx);
                    if cond(&rt.state) {
                        return;
                    }
                    assert!(Instant::now() < until, "query did not land");
                    std::thread::sleep(Duration::from_millis(10));
                }
            };
            settle_query(&mut rt, &|st| st.compare.page.is_some());
            assert!(rt.state.compare.page.as_ref().unwrap().matchup.is_none());
            assert_eq!(rt.state.compare.page.as_ref().unwrap().catalog.len(), 2);
            assert!(rt.state.compare.choosing.is_some());
            rt.update(|s, _| {
                s.compare.first = Some("claude-opus-4-6".into());
                s.compare.second = Some("gpt-5".into());
                s.compare.choosing = Some(CompareSide::Second);
            });
            rt.frame(1.0 / 60.0);
            settle_query(&mut rt, &|st| st.compare.page.as_ref().is_some_and(|p| p.matchup.is_some()));
            assert!(rt.state.compare.choosing.is_none());
            assert_eq!(rt.state.compare.first.as_deref(), Some("claude-opus-4-6"));
            assert_eq!(rt.state.compare.second.as_deref(), Some("gpt-5"));

            rt.update(|s, _| s.compare.hover = None);
            rt.frame(1.0 / 60.0);
            click(&mut rt, "compare/range/30d");
            settle_query(&mut rt, &|st| st.compare.page.as_ref().is_some_and(|p| p.range == Range::D30));
            assert!(rt.state.compare.page.as_ref().unwrap().matchup.is_some());
            assert!(rt.state.counter.is_some(), "a range change counts the figures from where they were");

            rt.update(|s, _| s.compare.hover = None);
            rt.frame(1.0 / 60.0);
            click(&mut rt, "compare/spend/$50");
            settle_query(&mut rt, &|st| {
                st.compare.page.as_ref().and_then(|p| p.matchup.as_ref()).is_some_and(|m| m.mileage.spend == Spend::Fifty)
            });
            assert!(rt.state.compare.choosing.is_none());
        }

        #[test]
        fn a_hidden_side_is_cleared_and_its_chooser_reopens() {
            let mut rt = runtime(paired(), true);
            let mut page = paired();
            page.matchup = None;
            page.catalog.retain(|m| m.model != "model-b");
            state::land_compare(
                &mut rt.state,
                (Some("model-a".into()), Some("model-b".into()), Range::All, Spend::Ten, Ok(page)),
            );
            assert_eq!(rt.state.compare.second, None);
            assert_eq!(rt.state.compare.choosing, Some(CompareSide::Second));
        }
    }


    fn wackcode_runtime() -> Runtime<State> {
        let mut s = State::new(Arc::new(Shared::default()));
        s.page = Page::WackCode;
        s.wackcode.range = Range::All;
        s.wackcode.page = Some(Arc::new(fixture::wackcode()));
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(s, view, (1240.0, 2000.0), env);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn wackcode_focus_copy_and_open_stay_local() {
        let mut rt = wackcode_runtime();
        let page = Arc::clone(rt.state.wackcode.page.as_ref().unwrap());
        let first = page.chat_rows[0].session_id.clone();
        let second = page.chat_rows[1].session_id.clone();

        click(&mut rt, "wackcode/legend/subagent");
        assert_eq!(rt.state.wackcode.focus.as_deref(), Some("subagent"));
        assert!(rt.find("wackcode/layer/code").is_some(), "the chart keeps its layers");
        click(&mut rt, "wackcode/legend/subagent");
        assert_eq!(rt.state.wackcode.focus, None);

        let row = format!("wackcode/chat/{first}");
        let copy = format!("wackcode/chat/{first}/copy");
        let (rx, ry) = rt.find(&row).unwrap();
        rt.pointer_move(rx, ry);
        rt.frame(1.0 / 60.0);
        click(&mut rt, &copy);
        assert_eq!(rt.state.wackcode.copied.as_deref(), Some(first.as_str()));
        assert!(!rt.state.wackcode.is_open(&first), "copying must not open the chat row");

        // The first fixture chat has more than sixty calls: the timeline opens
        // with sixty and a clickable reveal for the rest.
        let calls = fixture::wackcode_calls_for(&page.chat_rows[0]);
        let first_key = first.clone();
        rt.update(move |s, _| {
            s.wackcode.calls.insert(first_key.clone(), Ok(calls));
        });
        click(&mut rt, &format!("wackcode/chat/{second}"));
        click(&mut rt, &row);
        assert!(rt.state.wackcode.is_open(&first) && rt.state.wackcode.is_open(&second), "several chats open together");
        settle(&mut rt);
        assert!(rt.find(&format!("wackcode/timeline/{first}")).is_some(), "the open row has its timeline");
        assert!(rt.find(&format!("wackcode/more/{first}")).is_some(), "the sixty-call fold is offered");
        let (sx, sy) = rt.find(&format!("wackcode/timeline-scroll/{first}")).unwrap();
        let long_scroll = rect_of(&rt, &format!("wackcode/timeline-scroll/{first}"));
        assert!((long_scroll[3] - 300.0).abs() <= 0.5, "a long timeline stops at the 300pt cap: {long_scroll:?}");
        for _ in 0..10 {
            rt.wheel_xy(sx, sy, 0.0, -300.0);
            rt.frame(1.0 / 60.0);
        }
        settle(&mut rt);
        click(&mut rt, &format!("wackcode/more/{first}"));
        assert!(rt.state.wackcode.revealed.contains(&first));
        assert!(rt.find(&format!("wackcode/more/{first}")).is_none(), "the rest of the calls are shown");

        // A failed timeline offers a retry that drops the error for a fresh load.
        let second_key = second.clone();
        rt.update(move |s, _| {
            s.wackcode.calls.insert(second_key.clone(), Err("read failed".into()));
        });
        settle(&mut rt);
        assert!(rt.find(&format!("wackcode/retry/{second}")).is_some());
        click(&mut rt, &format!("wackcode/retry/{second}"));
        assert!(!rt.state.wackcode.calls.contains_key(&second), "retry clears the failure");

        click(&mut rt, &row);
        assert!(!rt.state.wackcode.is_open(&first), "clicking the row again closes it");

        let (project_key, project) = {
            let p = rt.state.wackcode.page.as_ref().unwrap();
            let p = p.projects.iter().find(|p| p.project != "unknown").unwrap();
            (format!("wackcode/project/{}", p.project), p.project.clone())
        };
        click(&mut rt, &project_key);
        assert_eq!(rt.state.projects.card.as_ref().map(|c| c.project.as_str()), Some(project.as_str()));
        assert_eq!(rt.state.projects.card.as_ref().map(|c| c.range), Some(Range::All));
        rt.update(|s, tx| {
            s.back(tx);
        });
        settle(&mut rt);
        assert_eq!(rt.state.page, Page::WackCode);

        // The purpose focus survives the card trip; the card opens at this
        // page's range and Back returns here.
        click(&mut rt, "wackcode/legend/subagent");
        let model = page.models[0].name.clone();
        click(&mut rt, &format!("wackcode/model-row/{model}"));
        let card = rt.state.models.card.as_ref().expect("the model row opened its card");
        assert_eq!(card.model, model);
        assert_eq!(card.range, Range::All);
        rt.update(|s, tx| {
            s.back(tx);
        });
        settle(&mut rt);
        assert_eq!(rt.state.page, Page::WackCode);
        assert_eq!(rt.state.wackcode.focus.as_deref(), Some("subagent"));

        // A range switch closes open chats and clears their timelines, while
        // a focus purpose survives until the next snapshot decides.
        rt.update(|s, _| { s.wackcode.open.insert(first.clone()); });
        rt.update(|s, _| s.wackcode.set_range(Range::D30));
        assert_eq!(rt.state.wackcode.range, Range::D30);
        assert!(rt.state.wackcode.open.is_empty());
        assert!(rt.state.wackcode.calls.is_empty());
        assert_eq!(rt.state.wackcode.focus.as_deref(), Some("subagent"));
    }

    #[test]
    fn wackcode_loads_a_timeline_on_open_and_refreshes_it_on_data_change() {
        use std::time::{Duration, Instant};
        let now = jiff::Timestamp::now().as_millisecond();
        let store = tt_core::store::Store::open(std::path::Path::new(":memory:")).unwrap();
        let ev = |id: &str, ts: i64, tokens: i64, purpose: &str| {
            tt_core::models::UsageEvent {
                source: tt_core::models::Source::WackCode,
                source_event_id: id.into(),
                ts,
                session_id: Some("session-w".into()),
                project: Some("/repo".into()),
                provider: Some("anthropic".into()),
                provider_name: None,
                model: Some("claude-opus-5-5".into()),
                input_tokens: tokens,
                output_tokens: 0,
                reasoning_tokens: None,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cache_write_1h_tokens: None,
                duration_ms: Some(1_000),
                ttft_ms: None,
                is_subagent: false,
                estimated: false,
                purpose: Some(purpose.into()),
                outcome: Some("completed".into()),
                workspace: None,
                subagent_id: None,
                mode: None,
            }
        };
        store
            .insert_events(&[ev("a", now - 120_000, 100, "chat"), ev("b", now - 60_000, 40, "title")])
            .unwrap();
        let shared = Arc::new(Shared::default());
        shared.store.set(Arc::new(store)).ok().unwrap();
        let mut s = State::new(Arc::clone(&shared));
        s.page = Page::WackCode;
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(s, view, (1240.0, 1200.0), env);
        rt.frame(0.0);
        let settle_query = |rt: &mut Runtime<State>, cond: &dyn Fn(&State) -> bool| {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                let mut tx = rune::Tx::at(0.0);
                state::poll(&mut rt.state, 0.0, &mut tx);
                if cond(&rt.state) {
                    return;
                }
                assert!(Instant::now() < until, "query did not land");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        settle_query(&mut rt, &|st| st.wackcode.page.is_some());
        rt.update(|_, _| {});
        settle(&mut rt);
        let page = Arc::clone(rt.state.wackcode.page.as_ref().unwrap());
        assert_eq!(page.calls, 2);
        assert_eq!(page.chat_rows[0].session_id, "session-w");
        let row = "wackcode/chat/session-w";
        let (rx, ry) = rt.find(row).unwrap();
        rt.pointer_move(rx, ry);
        rt.frame(1.0 / 60.0);
        click(&mut rt, row);
        assert!(rt.state.wackcode.is_open("session-w"));
        settle_query(&mut rt, &|st| st.wackcode.calls.contains_key("session-w"));
        rt.update(|_, _| {});
        settle(&mut rt);
        let calls = rt.state.wackcode.calls.get("session-w").unwrap().as_ref().unwrap();
        assert_eq!(calls.len(), 2, "the whole chat loads, not only the range");
        assert_eq!(calls[0].purpose, "code", "legacy main calls read as code");
        assert_eq!(calls[1].purpose, "title");
        assert!(rt.find("wackcode/calls/session-w").is_some());
        let scroll = rect_of(&rt, "wackcode/timeline-scroll/session-w");
        let timeline = rect_of(&rt, "wackcode/timeline/session-w");
        assert!((scroll[3] - 64.0).abs() <= 0.5, "two calls get a timeline as tall as their rows: {scroll:?}");
        assert!((timeline[3] - 78.0).abs() <= 0.5, "no blank gap under a short timeline: {timeline:?}");

        // Closing keeps the loaded cache; reopening is immediate.
        click(&mut rt, row);
        assert!(rt.state.wackcode.calls.contains_key("session-w"));
        click(&mut rt, row);
        assert!(rt.find("wackcode/calls/session-w").is_some());

        // A WackCode snapshot refresh keeps the open row and reloads its calls.
        rt.update(|s, _| {
            let mut next = s.wackcode.page.as_deref().unwrap().clone();
            next.total_tokens += 1;
            assert!(state::land_wackcode(s, Ok(next)));
        });
        assert!(rt.state.wackcode.is_open("session-w"));
        assert!(!rt.state.wackcode.calls.contains_key("session-w"));
        settle_query(&mut rt, &|st| st.wackcode.calls.contains_key("session-w"));
    }

    fn wackchatter_runtime() -> Runtime<State> {
        let mut s = State::new(Arc::new(Shared::default()));
        s.page = Page::WackChatter;
        s.wackchatter.range = Range::All;
        let (lib, page) = fixture::wackchatter();
        s.wackchatter.library = Some(Arc::new(lib));
        s.wackchatter.range_snap = Some(Arc::new(page));
        s.wackchatter.library_stamp = 1;
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(s, view, (1240.0, 2200.0), env);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn wackchatter_actions_show_all_and_focus_stay_local() {
        let mut rt = wackchatter_runtime();
        assert!(rt.find("wackchatter/cast").is_some());
        assert!(rt.find("wackchatter/features").is_some());
        click(&mut rt, "wackchatter/open");
        assert!(matches!(
            rt.state.shared.queued().last(),
            Some(Command::OpenWackChatter { library, character: None }) if library == "fixture-library"
        ));
        let seq = rt.state.wackchatter.open_seq;
        *rt.state.shared.open_result.lock().unwrap() = Some((seq, Err("Start WackChatter with this library to open it.".into())));
        let mut tx = rune::Tx::at(0.0);
        state::poll(&mut rt.state, 0.0, &mut tx);
        assert_eq!(rt.state.wackchatter.notice.as_deref(), Some("Start WackChatter with this library to open it."));

        rt.update(|s, _| s.wackchatter.notice = None);
        click_in_view(&mut rt, "wackchatter/show-all");
        assert!(rt.state.wackchatter.all_cast);
        assert!(rt.find("wackchatter/card/Oriel.png").is_some(), "the eighteenth character appears");
        click_in_view(&mut rt, "wackchatter/show-all");
        assert!(!rt.state.wackchatter.all_cast);

        click(&mut rt, "wackchatter/legend/summary");
        assert_eq!(rt.state.wackchatter.focus.as_deref(), Some("summary"));
        click(&mut rt, "wackchatter/legend/summary");
        assert_eq!(rt.state.wackchatter.focus, None);
    }

    #[test]
    fn wackchatter_landing_clears_stale_focus_and_hover_and_ignores_old_stamps() {
        let mut rt = wackchatter_runtime();
        rt.update(|s, _| {
            s.wackchatter.range = Range::D30;
            s.wackchatter.focus = Some("summary".into());
            s.wackchatter.hover_bucket = Some(2);
        });
        let mut next = (**rt.state.wackchatter.range_snap.as_ref().unwrap()).clone();
        next.range = Range::D30;
        next.features.retain(|f| f.name != "summary");
        let changed = state::land_wackchatter_range(&mut rt.state, Range::D30, 1, Ok(next.clone()));
        assert!(changed);
        assert_eq!(rt.state.wackchatter.focus, None, "a feature not in the new range clears");
        assert_eq!(rt.state.wackchatter.hover_bucket, None);
        assert!(!state::land_wackchatter_range(&mut rt.state, Range::D30, 99, Ok(next)), "an old stamp is ignored");
    }

    #[test]
    fn wackchatter_missing_library_is_an_explicit_state_not_an_empty_page() {
        let mut rt = wackchatter_runtime();
        let missing = tt_core::pages::wackchatter::wackchatter_library(std::path::Path::new("/nonexistent-home"))
            .unwrap();
        rt.update(|s, _| {
            s.wackchatter.library = Some(Arc::new(missing));
            s.wackchatter.range_snap = None;
        });
        rt.frame(0.0);
        assert!(rt.state.wackchatter.library.as_ref().unwrap().state == tt_core::pages::wackchatter::WackLibraryState::Missing);
        assert!(rt.find("wackchatter").is_some());
        assert!(rt.find("wackchatter/stats").is_none());
    }

    #[test]
    fn a_tokentrail_wackchatter_link_opens_stats_with_its_library_and_character() {
        let url = "tokentrail://wackchatter?library=2026%3A01&character=A%20%26%20B.png";
        let want = state::WackChatterLink {
            library: Some("2026:01".into()),
            character: Some("A & B.png".into()),
        };
        assert_eq!(state::tokentrail_link(url), Some(want.clone()));

        let mut rt = runtime();
        rt.update(|s, _| {
            let (lib, page) = fixture::wackchatter();
            s.wackchatter.library = Some(Arc::new(lib));
            s.wackchatter.range_snap = Some(Arc::new(page));
            s.wackchatter.library_stamp = 1;
        });
        rt.update(|s, tx| state::open_url(s, url, tx));
        assert_eq!(rt.state.page, Page::WackChatter);
        assert_eq!(rt.state.wackchatter.link, Some(want));
        assert!(rt.state.history.is_empty(), "a link opens the page fresh");
        rt.frame(1.0 / 60.0);
        assert!(rt.find("wackchatter").is_some(), "the Stats page is on screen, saying why it has no card");

        // The nav word leaves the link behind when the page is chosen again.
        click(&mut rt, "nav/wackchatter");
        assert_eq!(rt.state.page, Page::WackChatter);
        assert!(rt.state.wackchatter.link.is_none());

        // And so does leaving for another page.
        rt.update(|s, tx| state::open_url(s, url, tx));
        click(&mut rt, "nav/overview");
        assert_eq!(rt.state.page, Page::Overview);
        assert!(rt.state.wackchatter.link.is_none());
    }

    #[test]
    fn token_trail_links_accept_only_the_known_wackchatter_destination() {
        for bad in [
            "file:///etc/passwd",
            "https://wackchatter",
            "tokentrail://settings",
            "tokentrail://wackchatter/../../settings",
            "tokentrail://evil@wackchatter",
        ] {
            assert_eq!(state::tokentrail_link(bad), None, "{bad}");
        }
        assert_eq!(
            state::tokentrail_link("tokentrail://wackchatter?path=/etc/passwd&action=delete"),
            Some(state::WackChatterLink { library: None, character: None }),
            "unknown parameters are not carried"
        );
        let long = format!("tokentrail://wackchatter?library={}", "x".repeat(2049));
        assert_eq!(state::tokentrail_link(&long), None);
        let mut rt = runtime();
        rt.update(|s, tx| state::open_url(s, "file:///etc/passwd", tx));
        assert_eq!(rt.state.page, Page::Overview, "unknown links change nothing");
    }

    #[test]
    fn a_link_to_another_library_shows_an_explicit_unavailable_state() {
        let mut rt = wackchatter_runtime();
        rt.update(|s, tx| state::open_url(s, "tokentrail://wackchatter?library=other-library", tx));
        rt.frame(1.0 / 60.0);
        assert!(rt.find("wackchatter").is_some());
        assert!(rt.find("wackchatter/stats").is_none(), "another library's stats are not shown");

        rt.update(|s, tx| {
            state::open_url(s, "tokentrail://wackchatter?library=fixture-library&character=Oriel.png", tx)
        });
        rt.frame(1.0 / 60.0);
        assert!(matches!(rt.state.place(), state::Place::Character { ref character, .. } if character == "Oriel.png"));
        let colors = crate::pages::wackchatter::palette(&rt.state).unwrap().colors();
        assert!(colors.contains(&rune::Color::srgb(0xe6c46e)), "the linked character tints their card");

        // Back has nowhere else to go but their library.
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(rt.find("wackchatter/stats").is_some(), "the matching library shows its stats");
    }

    /// Their card, as the query would land it.
    fn land_character(rt: &mut Runtime<State>, i: usize, range: Range) {
        let card = fixture::character_card_for(i, range);
        rt.update(|s, _| {
            let id = card.character.clone();
            assert!(state::land_character(s, (id, range, 1, Ok(card))), "the open card took it in");
        });
        settle(rt);
    }

    #[test]
    fn a_portrait_opens_its_characters_card_and_back_returns_to_the_cast() {
        let mut rt = wackchatter_runtime();
        click_in_view(&mut rt, "wackchatter/show-all");
        settle(&mut rt);
        click_in_view(&mut rt, "wackchatter/card/Captain Ito.png");
        assert_eq!(
            rt.state.place(),
            state::Place::Character { character: "Captain Ito.png".into(), range: Range::All },
            "at the page's range"
        );
        assert!(rt.find("wackchatter/cast").is_none());
        land_character(&mut rt, 1, Range::All);
        for key in ["character/portrait", "character/numbers", "character/daily", "wackchatter/models", "character/personas"] {
            assert!(rt.find(key).is_some(), "{key} is on the card");
        }

        // WackChatter opens on them.
        click(&mut rt, "wackchatter/open");
        assert!(matches!(
            rt.state.shared.queued().last(),
            Some(Command::OpenWackChatter { character: Some(id), .. }) if id == "Captain Ito.png"
        ));

        click(&mut rt, "character/back");
        settle(&mut rt);
        assert_eq!(rt.state.place(), state::Place::Page(Page::WackChatter));
        assert!(rt.state.wackchatter.all_cast, "the cast is as it was left");

        // The first of them is the tall card; Escape and the nav word leave too.
        click_in_view(&mut rt, "wackchatter/top-card/Seraphine Vale.png");
        assert!(rt.state.wackchatter.card.is_some());
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.wackchatter.card.is_none());
        rt.update(|s, _| s.open_character("Nyx.png".into()));
        rt.frame(1.0 / 60.0);
        click(&mut rt, "nav/wackchatter");
        assert!(rt.state.wackchatter.card.is_none());
    }

    #[test]
    fn a_character_card_keeps_its_hover_until_the_range_moves_and_ignores_old_libraries() {
        let mut rt = wackchatter_runtime();
        rt.update(|s, _| s.open_character("Captain Ito.png".into()));
        land_character(&mut rt, 1, Range::All);
        rt.update(|s, _| s.wackchatter.card.as_mut().unwrap().hover = Some(5));

        let card = fixture::character_card_for(1, Range::All);
        let land = |s: &mut State, stamp, card: &tt_core::pages::character_card::CharacterCard| {
            state::land_character(s, (card.character.clone(), card.range, stamp, Ok(card.clone())))
        };
        assert!(!land(&mut rt.state, 1, &card), "an identical card changes nothing");
        let more = tt_core::pages::character_card::CharacterCard { replies: card.replies + 1, ..card };
        assert!(!land(&mut rt.state, 9, &more), "nor does one from a library no longer on screen");
        assert!(land(&mut rt.state, 1, &more));
        assert_eq!(rt.state.wackchatter.card.as_ref().unwrap().hover, Some(5));

        // A range picked on the card is the page's too.
        click(&mut rt, "character/range/30d");
        assert_eq!(rt.state.wackchatter.range, Range::D30);
        assert!(rt.find("character/numbers").is_some(), "the old figures stay up meanwhile");
        rt.update(|s, _| s.wackchatter.card.as_mut().unwrap().hover = Some(5));
        land_character(&mut rt, 1, Range::D30);
        assert_eq!(rt.state.wackchatter.card_page().unwrap().range, Range::D30);
    }

    #[test]
    fn when_and_how_you_play_end_on_one_line() {
        let rt = wackchatter_runtime();
        let (when, how) = (rect_of(&rt, "wackchatter/streaks"), rect_of(&rt, "wackchatter/chat-counts"));
        assert!(how[0] > when[0] + when[2], "side by side: {when:?} {how:?}");
        for (a, b) in [("wackchatter/busiest", "wackchatter/branched"), ("wackchatter/current", "wackchatter/longest_chat")] {
            let (a, b) = (rect_of(&rt, a), rect_of(&rt, b));
            assert!((a[1] - b[1]).abs() < 0.5 && (a[3] - b[3]).abs() < 0.5, "{a:?} level with {b:?}");
        }
    }

    #[test]
    fn a_hovered_bar_lights_where_it_stands_and_never_crosses_the_gap() {
        let mut rt = wackchatter_runtime();
        rt.update(|s, _| s.open_character("Captain Ito.png".into()));
        land_character(&mut rt, 1, Range::D30);
        let card = fixture::character_card_for(1, Range::D30);
        let columns = card.columns();
        let light = |rt: &mut Runtime<State>, k: usize| {
            let tt_core::pages::Column::Day(day) = columns[k] else { panic!("column {k} is a day") };
            rt.update(|s, _| s.wackchatter.card.as_mut().unwrap().hover = Some(k));
            rt.frame(1.0 / 60.0);
            let (lit, slot) = (format!("daily/lit/{k}"), format!("daily/slot/{}", card.days[day].date));
            let (lit, slot) = (rt.presented(&lit).unwrap().0, rt.presented(&slot).unwrap().0);
            assert!((lit[0] - slot[0]).abs() < 0.5 && (lit[2] - slot[2]).abs() < 0.5, "{lit:?} lights {slot:?}");
        };
        // From one bar to the next, then to a far one, a frame after each move.
        light(&mut rt, 2);
        light(&mut rt, 3);
        light(&mut rt, 22);
    }

    #[test]
    fn a_character_the_library_has_never_met_says_so() {
        let mut rt = wackchatter_runtime();
        rt.update(|s, _| s.open_character("Stranger.png".into()));
        rt.frame(1.0 / 60.0);
        assert!(rt.find("character/message").is_some());
        click(&mut rt, "character/back");
        assert!(rt.find("wackchatter/stats").is_some());
    }

    // ── the moving colour ───────────────────────────────────────────────

    #[test]
    fn the_colour_moves_without_building_the_page_again() {
        let mut rt = models_runtime();
        settle(&mut rt);
        // Whatever the page itself had to say is said.
        poll_once(&mut rt, 1.0);
        let (from, commits) = (rt.state.swirl.at(), rt.stats.commits);
        for i in 1..=60 {
            let t = 1.0 + i as f64 / 60.0;
            assert!(!state::poll(&mut rt.state, t, &mut rune::Tx::at(t)), "a step is no change to the page");
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.swirl.at() > from);
        assert_eq!(rt.stats.commits, commits);
    }

    #[test]
    fn overview_and_settings_have_no_moving_colour() {
        for mut rt in [runtime(), settings_runtime(Tab::Models, (1240.0, 820.0))] {
            settle(&mut rt);
            let from = rt.state.swirl.at();
            for i in 0..60 {
                poll_once(&mut rt, i as f64 / 60.0);
            }
            assert_eq!(rt.state.swirl.at(), from, "{:?}", rt.state.page);
        }
    }

    // ── settings ────────────────────────────────────────────────────────

    use crate::settings::{Pane, Show, Tab};
    use service::Change;
    use tt_core::names::NameChange;
    use tt_core::pages::project_folders::FolderChange;

    fn settings_runtime(tab: Tab, size: (f32, f32)) -> Runtime<State> {
        let mut s = State::new(Arc::new(Shared::default()));
        settings_scene(&mut s, fixture::settings());
        s.settings_tab(tab);
        let mut rt = Runtime::new(s, view, size, Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        settle(&mut rt);
        rt
    }

    fn type_text(rt: &mut Runtime<State>, typed: &str) {
        rt.ime(rune::Ime::Commit(typed.into()));
        rt.frame(1.0 / 60.0);
    }

    fn press(rt: &mut Runtime<State>, key: rune::Key) {
        rt.key(rune::KeyEvent { key, mods: rune::Mods::default() });
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn last_change(rt: &Runtime<State>) -> Change {
        match rt.state.shared.queued().pop() {
            Some(Command::Change(change)) => change,
            other => panic!("expected a change, got {other:?}"),
        }
    }

    fn open_of(rt: &Runtime<State>) -> String {
        rt.state.settings.open_model().unwrap().name.clone()
    }

    #[test]
    fn ticking_models_and_naming_the_merge_shows_it_at_once() {
        let mut rt = settings_runtime(Tab::Models, (1280.0, 820.0));
        let page = rt.state.settings.names.clone().unwrap();
        let sum = page.model("claude-opus-5").unwrap().tokens + page.model("gpt-5.6-sol").unwrap().tokens;

        // One tick starts a merge; with it under way a press on a row joins it.
        click(&mut rt, "settings/models/row/gpt-5.6-sol/tick");
        assert!(rt.find("settings/merge/go").is_some());
        click(&mut rt, "settings/merge/go");
        assert!(rt.state.shared.queued().is_empty(), "one model is not a merge");
        click(&mut rt, "settings/models/row/claude-opus-5");
        assert_eq!(rt.state.settings.models.picks, ["gpt-5.6-sol", "claude-opus-5"]);
        assert_eq!(rt.state.settings.into.text, "claude-opus-5", "it starts as the biggest");

        // Choosing another name, or typing one.
        click(&mut rt, "settings/merge/gpt-5.6-sol/keep");
        assert_eq!(rt.state.settings.into.text, "gpt-5.6-sol");
        click(&mut rt, "settings/merge/into");
        rt.update(|s, _| s.settings.into.set_selection(0, "gpt-5.6-sol".len()));
        type_text(&mut rt, "big one");
        assert_eq!(rt.state.settings.into.text, "big one");
        // A refresh underneath leaves the typed name alone.
        let refreshed = (*page).clone();
        rt.update(|s, _| {
            let mut next = refreshed;
            next.models[0].calls += 1;
            assert!(s.settings.land_names(0, Ok(next)));
        });
        assert_eq!(rt.state.settings.into.text, "big one");
        press(&mut rt, rune::Key::Enter);

        let merged = NameChange::Merge { names: vec!["gpt-5.6-sol".into(), "claude-opus-5".into()], into: "big one".into() };
        assert_eq!(last_change(&rt), Change::Names(merged));
        let ui = &rt.state.settings;
        assert_eq!(ui.names.as_ref().unwrap().model("big one").unwrap().tokens, sum);
        assert_eq!((open_of(&rt).as_str(), ui.models.picks.len()), ("big one", 0));
        assert_eq!(ui.toast.as_ref().unwrap().text, "2 models merged into big one");
        // A snapshot read before the write would undo it on screen.
        let old = (*page).clone();
        rt.update(|s, _| assert!(!s.settings.land_names(0, Ok(old))));
        assert!(rt.state.settings.names.as_ref().unwrap().model("big one").is_some());

        click(&mut rt, "settings/undo");
        assert_eq!(rt.state.shared.queued().last(), Some(&Command::Undo(1)));
        assert!(rt.state.settings.names.as_ref().unwrap().model("big one").is_none());
        assert!(rt.state.settings.toast.is_none() && rt.find("settings/undo").is_none());
    }

    #[test]
    fn merge_with_readies_the_search_and_escape_lets_go() {
        let mut rt = settings_runtime(Tab::Models, (1280.0, 820.0));
        click(&mut rt, "settings/merge-with");
        assert_eq!(rt.state.settings.models.picks, ["claude-opus-5-5"]);
        type_text(&mut rt, "gpt-6");
        assert_eq!(rt.state.settings.models.search.text, "gpt-6", "the search had the caret");
        assert!(rt.find("settings/models/row/claude-opus-5").is_none());
        assert!(rt.find("settings/models/row/gpt-6-sol").is_some());
        press(&mut rt, rune::Key::Escape);
        assert!(!rt.state.settings.models.merging());
        assert_eq!(rt.state.settings.models.search.text, "gpt-6");
        press(&mut rt, rune::Key::Escape);
        assert_eq!(rt.state.settings.models.search.text, "");
        // A raw name finds the model it is shown as.
        rt.update(|s, _| s.settings.models.search = rune::TextEdit::new("zai-glm"));
        settle(&mut rt);
        assert!(rt.find("settings/models/row/GLM-5.3").is_some());
    }

    #[test]
    fn renaming_hiding_and_letting_a_raw_name_go() {
        let mut rt = settings_runtime(Tab::Models, (1280.0, 820.0));
        click(&mut rt, "settings/start-rename");
        // The whole name is selected, so typing replaces it.
        type_text(&mut rt, "opus");
        press(&mut rt, rune::Key::Enter);
        assert_eq!(last_change(&rt), Change::Names(NameChange::Merge { names: vec!["claude-opus-5-5".into()], into: "opus".into() }));
        assert_eq!(open_of(&rt), "opus");
        click(&mut rt, "settings/raw/claude-opus-5.5/0/separate");
        assert_eq!(last_change(&rt), Change::Names(NameChange::Separate { raw: "claude-opus-5.5".into() }));
        assert!(rt.state.settings.names.as_ref().unwrap().model("claude-opus-5.5").is_some());
        click(&mut rt, "settings/hide");
        assert_eq!(last_change(&rt), Change::Names(NameChange::Hide { name: "opus".into() }));
        assert_ne!(open_of(&rt), "opus", "the next model opens");
        click(&mut rt, "settings/models/list/show/hidden");
        assert_eq!(open_of(&rt), "opus", "the biggest hidden one");
        assert!(rt.find("settings/models/row/opus/tick").is_none(), "a hidden model isn't merged");
        click(&mut rt, "settings/unhide");
        assert_eq!((rt.state.settings.models.show, open_of(&rt).as_str()), (Show::All, "opus"));
    }

    #[test]
    fn a_press_on_the_strip_splits_and_a_bead_drags() {
        let mut rt = settings_runtime(Tab::Models, (1280.0, 820.0));
        rt.update(|s, _| s.settings_row("deepseek-v4.1-flash-1017", true));
        settle(&mut rt);
        click(&mut rt, "settings/start-split");
        assert_eq!(rt.state.settings.split.as_ref().unwrap().raw, "deepseek-flash", "the one already split comes first");
        settle(&mut rt);
        let [x, y, w, h] = rt.presented("settings/strip").unwrap().0;
        let days = rt.state.settings.names.as_ref().unwrap().usage.days("deepseek-flash").unwrap().1.len() as f32;
        let at = |day: f32| x + (day + 0.5) / days * w;

        rt.pointer_move(at(70.0), y + h / 2.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.settings.split.as_ref().unwrap().hover, Some(70));
        rt.pointer_down(at(70.0), y + h / 2.0);
        rt.pointer_up(at(70.0), y + h / 2.0);
        settle(&mut rt);
        assert!(rt.state.shared.queued().is_empty(), "nothing is written until it has a name");
        type_text(&mut rt, "flash-x");
        press(&mut rt, rune::Key::Enter);
        let Change::Names(NameChange::Split { raw, at: cut, name }) = last_change(&rt) else { panic!("a split") };
        assert_eq!((raw.as_str(), name.as_str()), ("deepseek-flash", "flash-x"));
        assert!(rt.state.settings.names.as_ref().unwrap().model("flash-x").is_some());

        // Drag that bead four days on; it never passes its neighbour.
        settle(&mut rt);
        let bead = x + 70.0 / days * w;
        rt.pointer_move(bead, y + 30.0);
        rt.pointer_down(bead, y + 30.0);
        rt.pointer_move(x + 74.0 / days * w, y + 30.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(x + 74.0 / days * w, y + 30.0);
        settle(&mut rt);
        let Change::Names(NameChange::MoveSplit { at: from, to, .. }) = last_change(&rt) else { panic!("a move") };
        assert_eq!(from, cut);
        assert_eq!(((to - from) as f64 / 86_400_000.0).round(), 4.0);

        click(&mut rt, &format!("settings/stretch/{to}/drop"));
        assert!(matches!(last_change(&rt), Change::Names(NameChange::Unsplit { at, .. }) if at == to));
        assert!(rt.state.settings.names.as_ref().unwrap().model("flash-x").is_none());
    }

    #[test]
    fn suggestions_are_answered_one_by_one_or_together() {
        let mut rt = settings_runtime(Tab::Models, (1280.0, 820.0));
        let waiting = rt.state.settings.waiting(Tab::Models);
        assert_eq!(waiting, 5);
        click(&mut rt, "settings/offers");
        click(&mut rt, "settings/offer/hy4-preview/no");
        assert_eq!(rt.state.settings.waiting(Tab::Models), waiting - 1);
        assert_eq!(rt.state.settings.models.pane, Pane::Offers, "the rest stay up");
        click(&mut rt, "settings/offers/all");
        assert_eq!(rt.state.settings.waiting(Tab::Models), 0);
        assert!(rt.state.settings.names.as_ref().unwrap().model("codex-auto-title").unwrap().hidden);
        assert!(rt.find("settings/offers").is_none(), "with none left there is no line for them");
        assert_eq!(rt.state.settings.models.pane, Pane::Open);
    }

    /// A suggestion says what it is about at every size: both folders (or the
    /// name) and both answers have room.
    #[test]
    fn every_suggestion_names_what_it_is_about() {
        for size in [(940.0, 640.0), (1100.0, 700.0), (1280.0, 820.0), (1900.0, 1100.0)] {
            let mut rt = settings_runtime(Tab::Models, size);
            click(&mut rt, "settings/offers");
            settle(&mut rt);
            let wide = |rt: &Runtime<State>, key: String| {
                let [x, _, w, _] = rt.presented(&key).unwrap_or_else(|| panic!("{key} is drawn")).0;
                assert!(w >= 40.0 && x + w <= size.0, "{key} is {w} wide at {size:?}");
            };
            for o in &rt.state.settings.names.clone().unwrap().suggestions {
                for part in ["what", "yes", "no"] {
                    wide(&rt, format!("settings/offer/{}/{part}", o.name));
                }
            }
            click(&mut rt, "settings/tab/projects");
            click(&mut rt, "settings/offers");
            settle(&mut rt);
            for o in &rt.state.settings.folders.clone().unwrap().offers {
                for part in ["says", "side/0", "side/1", "yes", "no"] {
                    wide(&rt, format!("settings/offer/{}/{part}", o.from));
                }
            }
        }
    }

    #[test]
    fn keeping_a_moved_project_changes_nothing_and_splitting_it_makes_two() {
        let mut rt = settings_runtime(Tab::Projects, (1280.0, 820.0));
        click(&mut rt, "settings/offers");
        let page = rt.state.settings.folders.clone().unwrap();
        let moved = page.offers.iter().find(|o| o.why == tt_core::pages::project_folders::Why::Moved).unwrap().clone();
        let total = page.project(&moved.to).unwrap().tokens;
        click(&mut rt, &format!("settings/offer/{}/yes", moved.from));
        let kept = rt.state.settings.folders.clone().unwrap();
        assert_eq!((kept.projects.len(), kept.project(&moved.to).unwrap().tokens), (page.projects.len(), total));
        assert!(!kept.offers.contains(&moved));
        click(&mut rt, "settings/undo");
        click(&mut rt, &format!("settings/offer/{}/no", moved.from));
        let split = rt.state.settings.folders.clone().unwrap();
        assert_eq!(split.projects.len(), page.projects.len() + 1);
        assert_eq!(split.project(&moved.from).unwrap().tokens + split.project(&moved.to).unwrap().tokens, total);
    }

    #[test]
    fn projects_merge_into_one_of_them_and_take_a_colour() {
        let mut rt = settings_runtime(Tab::Projects, (1280.0, 820.0));
        let projects = rt.state.settings.folders.clone().unwrap().projects.clone();
        let (a, b) = (projects[3].project.clone(), projects[4].project.clone());
        click(&mut rt, &format!("settings/projects/row/{a}/tick"));
        click(&mut rt, &format!("settings/projects/row/{b}/tick"));
        assert_eq!(rt.state.settings.kept(), Some(a.as_str()));
        click(&mut rt, &format!("settings/merge/{b}/keep"));
        click(&mut rt, "settings/merge/go");
        assert_eq!(last_change(&rt), Change::Folders(FolderChange::Merge { projects: vec![a.clone(), b.clone()], into: b.clone() }));
        assert_eq!(rt.state.settings.open_project().unwrap().project, b);
        click(&mut rt, "settings/colour/white");
        assert_eq!(last_change(&rt), Change::Folders(FolderChange::Pin { project: b.clone(), color: Some("#e8e8e8".into()) }));
        click(&mut rt, "settings/undo");
        assert_eq!(rt.state.settings.open_project().unwrap().paint.pin, Some("#7c5cff".into()));

        // An ignored folder, typed without its slash, covers all beneath it.
        click(&mut rt, "settings/projects/list/show/ignored");
        click(&mut rt, "settings/ignore");
        assert!(!matches!(last_change_or_none(&rt), Some(Change::Folders(FolderChange::Ignore { .. }))), "nothing typed yet");
        click(&mut rt, "settings/rule");
        type_text(&mut rt, "~/dev");
        press(&mut rt, rune::Key::Enter);
        assert_eq!(last_change(&rt), Change::Folders(FolderChange::Ignore { folder: "~/dev".into() }));
        let page = rt.state.settings.folders.clone().unwrap();
        assert_eq!(page.rules[0], "~/dev/");
        assert!(page.ignored[0].len() > 5 && rt.find("settings/unignore").is_some());
    }

    fn last_change_or_none(rt: &Runtime<State>) -> Option<Change> {
        match rt.state.shared.queued().pop() {
            Some(Command::Change(change)) => Some(change),
            _ => None,
        }
    }

    #[test]
    fn the_message_goes_on_its_own_and_then_the_window_rests() {
        let mut rt = settings_runtime(Tab::Models, (1280.0, 820.0));
        click(&mut rt, "settings/hide");
        let s = &mut rt.state;
        let poll = |s: &mut State, t: f64| state::poll(s, t, &mut rune::Tx::at(t));
        poll(s, 100.0);
        poll(s, 100.0 + crate::settings::TOAST_SECS - 0.1);
        assert!(s.settings.toast.is_some());
        assert!(poll(s, 100.0 + crate::settings::TOAST_SECS), "its going is drawn");
        assert!(s.settings.toast.is_none());
        assert!(!poll(s, 108.0));
    }

    #[test]
    fn everything_stays_in_the_smallest_window() {
        for tab in Tab::ALL {
            let mut rt = settings_runtime(tab, (940.0, 640.0));
            let inside = |rt: &Runtime<State>, key: &str| {
                let [x, y, w, h] = rt.presented(key).unwrap_or_else(|| panic!("{key} is drawn")).0;
                assert!(x >= 0.0 && x + w <= 940.0 && y + h <= 640.0, "{key} at {x} {y} {w} {h}");
            };
            inside(&rt, "nav/settings");
            match tab {
                Tab::Models => {
                    inside(&rt, "settings/hide");
                    click(&mut rt, "settings/offers");
                    settle(&mut rt);
                    inside(&rt, "settings/offer/hy4-preview/no");
                    rt.update(|s, _| s.settings_row("deepseek-v4.1-flash-1017", true));
                    rt.update(|s, _| s.start_split("deepseek-flash"));
                    settle(&mut rt);
                    inside(&rt, "settings/split/done");
                }
                Tab::Projects => inside(&rt, "settings/colour/auto"),
                Tab::Sources => {
                    inside(&rt, "settings/sync");
                    inside(&rt, "settings/prices/keep");
                    inside(&rt, "settings/prices/check");
                    inside(&rt, "settings/bring-over");
                }
            }
        }
    }

    #[test]
    fn sources_sync_export_and_bring_over_answer_where_they_were_asked() {
        let mut rt = settings_runtime(Tab::Sources, (1280.0, 820.0));
        click(&mut rt, "settings/sync");
        click(&mut rt, "settings/export/json");
        click(&mut rt, "settings/export/csv");
        click(&mut rt, "settings/bring-over");
        let queued = rt.state.shared.queued();
        assert_eq!(queued, [Command::SyncNow, Command::Export(tt_core::export::Format::Json), Command::BringOverTt1], "one export at a time");
        let shared = Arc::clone(&rt.state.shared);
        // A pass that was already under way doesn't answer.
        *shared.pass.lock().unwrap() = service::Pass { answers: 0, stats: vec![] };
        state::poll(&mut rt.state, 1.0, &mut rune::Tx::at(1.0));
        assert!(rt.state.settings.sync.is_some());
        *shared.pass.lock().unwrap() = service::Pass { answers: 1, stats: vec![("codex".into(), Ok(3))] };
        *shared.export.lock().unwrap() = Some(service::Export::Done("/x/tokentrail.json".into()));
        *shared.brought.lock().unwrap() = Some((3, Ok(12)));
        assert!(state::poll(&mut rt.state, 2.0, &mut rune::Tx::at(2.0)));
        let ui = &rt.state.settings;
        assert!(ui.sync.is_none() && ui.synced && ui.bringing.is_none());
        assert_eq!(ui.brought, Some(Ok(12)));
        rt.update(|_, _| {});
        settle(&mut rt);
        assert!(rt.find("settings/show/export").is_some());
    }

    #[test]
    fn prices_are_checked_when_asked_and_the_switch_stops_the_rest() {
        let mut rt = settings_runtime(Tab::Sources, (1280.0, 820.0));
        let shared = Arc::clone(&rt.state.shared);
        let poll = |rt: &mut Runtime<State>, t: f64| {
            let changed = state::poll(&mut rt.state, t, &mut rune::Tx::at(t));
            rt.update(|_, _| {});
            settle(rt);
            changed
        };
        click(&mut rt, "settings/prices/check");
        settle(&mut rt);
        assert!(rt.find("settings/prices/check").is_none(), "it says it is checking in the click's frame");
        rt.update(|s, _| s.check_prices());
        assert_eq!(shared.queued(), [Command::CheckPrices]);
        // Not while the service is busy, nor while models.dev is being asked.
        assert!(!poll(&mut rt, 1.0));
        shared.prices.lock().unwrap().asking = true;
        shared.applied.store(1, Ordering::SeqCst);
        poll(&mut rt, 2.0);
        assert!(rt.find("settings/prices/check").is_none());
        *shared.prices.lock().unwrap() = service::PriceCheck::default();
        shared.prices.lock().unwrap().failed = Some("Couldn't reach models.dev.".into());
        assert!(poll(&mut rt, 3.0));
        assert!(rt.state.settings.checking.is_none() && rt.find("settings/prices/check").is_some(), "and it can be asked again");
        assert!(!poll(&mut rt, 4.0), "then the window rests");

        assert!(shared.keep_prices.load(Ordering::SeqCst));
        click(&mut rt, "settings/prices/keep");
        assert!(!shared.keep_prices.load(Ordering::SeqCst));
        click(&mut rt, "settings/prices/keep");
        assert!(shared.keep_prices.load(Ordering::SeqCst));
        assert_eq!(shared.queued().len(), 1, "the switch writes nothing to the history");
    }

    /// The whole way round on a real store: the click, the write, the page
    /// that comes back, and the undo.
    #[test]
    fn a_merge_is_written_read_back_and_undone_exactly() {
        let dir = std::env::temp_dir().join(format!("tt-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(tt_core::store::Store::open(&dir.join("t.db")).unwrap());
        let event = |id: &str, model: &str, tokens: i64| tt_core::models::UsageEvent {
            source: tt_core::models::Source::Codex,
            source_event_id: id.into(),
            ts: 1_790_000_000_000,
            session_id: None,
            project: None,
            provider: None,
            provider_name: None,
            model: Some(model.into()),
            input_tokens: tokens,
            output_tokens: 0,
            reasoning_tokens: None,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent: false,
            estimated: false,
            purpose: None,
            outcome: None,
            workspace: None,
            subagent_id: None,
            mode: None,
        };
        store.insert_events(&[event("1", "gpt-a", 900), event("2", "gpt-b", 50), event("3", "gpt-c", 7)]).unwrap();
        let before = store.settings().unwrap();

        let shared = Arc::new(Shared::default());
        let _ = shared.store.set(Arc::clone(&store));
        let mut s = State::new(Arc::clone(&shared));
        s.page = Page::Settings;
        let mut rt = Runtime::new(s, view, (1280.0, 820.0), Env { system_dark: true, scale: 1.0 });
        let settled = |rt: &mut Runtime<State>, until: &dyn Fn(&State) -> bool| {
            let give_up = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                state::poll(&mut rt.state, 0.0, &mut rune::Tx::at(0.0));
                if until(&rt.state) {
                    break;
                }
                assert!(std::time::Instant::now() < give_up, "the page never landed");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            rt.update(|_, _| {});
            settle(rt);
        };
        settled(&mut rt, &|s| s.settings.names.is_some() && s.settings.folders.is_some());
        click(&mut rt, "settings/models/row/gpt-a/tick");
        click(&mut rt, "settings/models/row/gpt-b/tick");
        click(&mut rt, "settings/merge/go");
        let shown = rt.state.settings.names.clone().unwrap();
        service::run_queued(&shared);
        assert_eq!(*shown, tt_core::pages::model_names::names_page(&store).unwrap(), "the click showed what was written");
        settled(&mut rt, &|s| s.settings.names.as_ref().is_some_and(|p| p.models.len() == 2));

        click(&mut rt, "settings/undo");
        service::run_queued(&shared);
        assert_eq!(store.settings().unwrap(), before, "every table is as it was");
        settled(&mut rt, &|s| s.settings.names.as_ref().is_some_and(|p| p.models.len() == 3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wackchatter_is_loaded_before_its_first_visit_without_redrawing_the_page_on_screen() {
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};

        let store = Arc::new(tt_core::store::Store::open(std::path::Path::new(":memory:")).unwrap());
        let shared = Arc::new(Shared::default());
        let _ = shared.store.set(store);
        let mut s = State::new(Arc::clone(&shared));
        let poll = |s: &mut State| state::poll(s, 0.0, &mut rune::Tx::at(0.0));
        let until = Instant::now() + Duration::from_secs(20);
        while s.overview.is_none() {
            poll(&mut s);
            assert!(Instant::now() < until, "the overview never landed");
            std::thread::sleep(Duration::from_millis(5));
        }
        // The overview's own figures have finished counting.
        s.counter = None;
        assert!(s.wackchatter.library.is_none(), "nothing is asked for before the library's first stamp");

        // Whatever library this machine has, or none, the page has its answer.
        shared.wackchatter_stamp.store(1, Ordering::SeqCst);
        let loaded = |s: &State| {
            s.wackchatter.library.as_ref().is_some_and(|l| {
                l.state != tt_core::pages::wackchatter::WackLibraryState::Ready || s.wackchatter.range_snap.is_some()
            })
        };
        while !loaded(&s) {
            assert!(!poll(&mut s), "the overview draws nothing for a page behind it");
            assert!(Instant::now() < until, "WackChatter never loaded");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(s.page, Page::Overview);

        // Loaded once, it waits for a visit before it reads a changed library.
        poll(&mut s);
        shared.wackchatter_stamp.store(2, Ordering::SeqCst);
        for _ in 0..40 {
            poll(&mut s);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(s.wackchatter.library_stamp, 1);
        s.go(Page::WackChatter, &mut rune::Tx::at(0.0));
        assert!(loaded(&s), "the visit opens on what is already there");
        while s.wackchatter.library_stamp != 2 {
            poll(&mut s);
            assert!(loaded(&s), "and keeps it through the refresh");
            assert!(Instant::now() < until, "the visit never refreshed");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn every_pages_query_wakes_the_window_when_it_lands() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{Duration, Instant};

        let store = Arc::new(tt_core::store::Store::open(std::path::Path::new(":memory:")).unwrap());
        let shared = Arc::new(Shared::default());
        let _ = shared.store.set(store);
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_cb = Arc::clone(&wakes);
        let mut s = State::new(shared);
        s.set_waker(Arc::new(move || {
            wakes_cb.fetch_add(1, Ordering::SeqCst);
        }));

        for page in [Page::Compare, Page::WackCode, Page::WackChatter] {
            wakes.store(0, Ordering::SeqCst);
            s.page = page;
            let mut tx = rune::Tx::at(0.0);
            state::poll(&mut s, 0.0, &mut tx);
            let until = Instant::now() + Duration::from_secs(5);
            while wakes.load(Ordering::SeqCst) == 0 {
                assert!(Instant::now() < until, "{page:?} query finished without waking the window");
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut tx = rune::Tx::at(0.1);
            assert!(state::poll(&mut s, 0.1, &mut tx), "{page:?} snapshot did not land after wake");
        }
    }

    #[test]
    fn a_models_activity_strip_reads_its_bucket_under_the_pointer() {
        let mut rt = families_runtime(true);
        settle(&mut rt);
        let model = rt.state.families.card_page().unwrap().models[0].model.clone();
        let key = format!("family-card/strip/{model}");
        for _ in 0..24 {
            if rt.find(&key).is_some_and(|(_, y)| y < 600.0) {
                break;
            }
            scroll_down(&mut rt, 1);
        }
        settle(&mut rt);
        hover(&mut rt, &key);
        let (name, first) = rt.state.families.strip_hover.clone().expect("a bucket");
        assert_eq!(name, model);
        let [x, y, w, h] = rect_of(&rt, &key);
        rt.pointer_move(x + w - 1.0, y + h / 2.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.families.strip_hover.clone().is_some_and(|(_, k)| k > first), "further along, a later one");
        rt.pointer_move(x + w / 2.0, 5.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.families.strip_hover, None);
    }

    /// Every `glow` is a picture and blur passes of its own on each frame it
    /// moves, so a page draws a few of them however much history it shows.
    #[test]
    fn a_busy_page_draws_few_glows() {
        let glows = |scene: &str| {
            let mut s = State::new(Arc::new(Shared::default()));
            SCENES.iter().find(|(name, _)| *name == scene).expect("a scene").1(&mut s);
            let mut rt = Runtime::new(s, view, (1440.0, 900.0), Env { system_dark: true, scale: 1.0 });
            rt.frame(0.0);
            settle(&mut rt);
            rt.layer_drop_shadows().len()
        };
        for scene in ["overview", "models", "families", "family-card", "model-card"] {
            let n = glows(scene);
            assert!((1..=30).contains(&n), "{scene} draws {n}");
        }
    }

    /// What a page's arrival costs a frame, over real history, at the window
    /// size and scale of a Retina laptop. Prints a line a page; run before and
    /// after touching a chart, a glow or a count:
    ///
    /// `TOKENTRAIL_DB=copy.db cargo test --release -p tokentrail arrival_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "a benchmark; needs a GPU and TOKENTRAIL_DB"]
    fn arrival_cost() {
        const FPS: f64 = 120.0;
        assert!(std::env::var_os("TOKENTRAIL_DB").is_some(), "name a copy of the database");
        let mut spec = AppSpec::without_init("TokenTrail", (1440.0, 900.0), view);
        spec.fonts = FONTS;
        spec.families = ("Geist", "Geist Mono");
        spec.poll = Some(state::poll);
        let app = spec
            .with_init(|| {
                let mut s = State::new(Arc::new(Shared::default()));
                synced(&mut s);
                s.page = Page::Settings;
                s.overview = fixture::live(Range::All).map(Arc::new);
                s.models.page = fixture::live_models(Range::All).map(|(p, _)| Arc::new(p));
                s.families.page = fixture::live_families(Range::All).map(|(p, _)| Arc::new(p));
                s.projects.page = fixture::live_projects(Range::All).map(|(p, _)| Arc::new(p));
                s.trends.page = fixture::live_trends(Range::All).map(Arc::new);
                s
            })
            .compositor(aurora::Aurora::default());
        let config = rune::tooling::HeadlessStepperConfig::default().size(1440.0, 900.0).scale(2.0).fps(FPS).gpu_timestamps(true);
        let mut app = app.headless_stepper(config).expect("a GPU");
        app.step_frames(60).expect("settings");

        let top = |app: &rune::tooling::HeadlessStepper<State>| {
            let s = app.state();
            let model = s.models.page.as_ref().and_then(|p| p.rows.first()).map(|r| r.model.clone());
            let family = s.families.page.as_ref().and_then(|p| p.rows.iter().find(|r| !r.is_other)).map(|r| r.family.clone());
            (model.expect("a model"), family.expect("a family"))
        };
        let (model, family) = top(&app);
        let (_, model_card) = fixture::live_models(Range::All).expect("models");
        let (_, family_card) = fixture::live_families(Range::All).expect("families");
        app.state_mut().models.snap = Some(state::CardSnap { model: model.clone(), range: Range::All, card: model_card.map(Arc::new) });
        app.state_mut().families.snap =
            Some(state::FamilyCardSnap { family: family.clone(), range: Range::All, card: family_card.map(Arc::new) });

        println!("{:14} {:>15} {:>15} {:>15} {:>13} {:>8} {:>17}", "", "gpu ms p50/p95", "update p50/p95", "encode p50/p95", "passes p50/max", "at rest", "first frame");
        let mut run = |name: &str, open: &dyn Fn(&mut State, &mut rune::Tx)| {
            // The first visit compiles and warms; the later ones are timed.
            let mut frames = Vec::new();
            let mut rest = 0;
            // What the click waits for: on the first visit, then the slowest after.
            let mut first = (0.0, 0.0f64);
            for visit in 0..4 {
                app.update(|s, tx| s.go(Page::Settings, tx));
                app.step_frames(40).expect("settings");
                app.update(|s, tx| open(s, tx));
                let arrival = app.step_frames((1.1 * FPS) as usize).expect("an arrival");
                if visit > 0 {
                    first.1 = first.1.max(arrival[0].total_cpu_ms());
                    frames.extend(arrival);
                } else {
                    first.0 = arrival[0].total_cpu_ms();
                }
                rest = app.step_frames(10).expect("at rest").last().map_or(0, |f| f.extra_passes);
            }
            let spread = |of: &dyn Fn(&rune::tooling::PassTimings) -> f64| {
                let mut v: Vec<f64> = frames.iter().map(of).collect();
                v.sort_by(f64::total_cmp);
                (v[v.len() / 2], v[v.len() * 95 / 100], v[v.len() - 1])
            };
            let (gpu, update, encode) = (spread(&|f| f.gpu_ms.unwrap_or(0.0)), spread(&|f| f.update_ms), spread(&|f| f.encode_ms));
            let passes = spread(&|f| f.extra_passes as f64);
            println!(
                "{name:14} {:7.2}/{:7.2} {:7.2}/{:7.2} {:7.2}/{:7.2} {:6}/{:6} {rest:8} {:8.2}/{:8.2}",
                gpu.0, gpu.1, update.0, update.1, encode.0, encode.1, passes.0, passes.2, first.0, first.1
            );
        };
        run("overview", &|s, tx| s.go(Page::Overview, tx));
        run("models", &|s, tx| s.go(Page::Models, tx));
        run("families", &|s, tx| s.go(Page::Families, tx));
        run("projects", &|s, tx| s.go(Page::Projects, tx));
        run("trends", &|s, tx| s.go(Page::Trends, tx));
        run("model card", &|s, tx| {
            s.go(Page::Models, tx);
            s.open_card(model.clone());
        });
        run("family card", &|s, tx| {
            s.go(Page::Families, tx);
            s.open_family(family.clone());
        });
    }
}
