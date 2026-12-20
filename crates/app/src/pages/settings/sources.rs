//! Sources: where every harness's calls are read from, what has been kept,
//! and TokenTrail's own files.

use rune::{Align, Color, Cursor, El, GridTrack, Shape, canvas, col, el, row, text};
use tt_core::export::Format;
use tt_core::pages::sources::{Harness, Kept, Place, SourcesPage, TREND_DAYS};

use super::*;
use crate::motion;
use crate::pages::projects::display_path;
use crate::service::Export;
use crate::settings::date;

pub fn summary(page: &SourcesPage) -> String {
    let here = page.harnesses.iter().filter(|h| h.places.iter().any(|p| p.found)).count();
    format!("{} on this mac · read every 30 seconds", plural(here, "harness", "harnesses"))
}

pub fn view(s: &State, frame: Frame) -> El {
    let Some(page) = s.settings.sources.as_deref() else { return el() };
    let width = frame.list + frame.gap + frame.pane;
    let narrow = width < 1000.0;
    // Six figures in a row: their words get shorter before the table does.
    col().child(stats(s, page, width < 1300.0).key("settings/sources/stats")).child(harnesses(s, page, narrow).key("settings/sources/harnesses"))
}

// ── TokenTrail's own files ──────────────────────────────────────────────

fn stat(key: &str, value: El, label: String, act: Option<El>) -> El {
    let mut under = row().mt(8.0).gap(12.0).child(text(label).font(theme::LABEL).color(theme::dim()).nowrap());
    if let Some(act) = act {
        under = under.child(act);
    }
    col().key(format!("settings/stat/{key}")).child(value).child(under)
}

fn value(shown: String) -> El {
    text(shown).font(theme::CARD_STAT).color(theme::bright()).nowrap()
}

fn show(key: &str, path: &std::path::Path, narrow: bool) -> El {
    let path = path.to_string_lossy().to_string();
    link(format!("settings/show/{key}"), if narrow { "show".into() } else { "show in finder".into() }).on_press(move |_: &mut State, tx: &mut Tx| super::reveal(&path, tx))
}

/// models.dev, when its prices were last read, and the switch that keeps
/// TokenTrail asking.
fn prices(s: &State, page: &SourcesPage) -> El {
    let ui = &s.settings;
    let on = s.shared.keep_prices.load(std::sync::atomic::Ordering::SeqCst);
    let asking = ui.checking.is_some() || ui.prices.asking;
    let label = match &ui.prices.failed {
        _ if asking => "checking prices…".to_string(),
        Some(e) => {
            let mut chars = e.trim_end_matches('.').chars();
            chars.next().map(|c| c.to_lowercase().chain(chars).collect()).unwrap_or_default()
        }
        None if page.prices > 0 => format!("prices checked {}", when(page.prices, jiff::Timestamp::now().as_millisecond())),
        None => "prices not checked yet".into(),
    };
    let act = (!asking).then(|| link("settings/prices/check".into(), "check now".into()).on_press(|s: &mut State| s.check_prices()));
    let knob = el().key("settings/prices/knob").size(12.0, 12.0).radius(6.0).frame_motion(motion::GLIDE);
    let mut track = el().size(30.0, 18.0).radius(9.0);
    let knob = if on {
        track = track.fill(Color::WHITE.alpha(0.2));
        knob.fill(Color::WHITE).drop_shadow(0.0, 0.0, 9.0, Color::WHITE.alpha(0.7)).absolute(15.0, 3.0)
    } else {
        track = track.fill(Color::WHITE.alpha(0.08));
        knob.fill(Color::srgb(0x6a6a6a)).absolute(3.0, 3.0)
    };
    let switch = col()
        .key("settings/prices/keep")
        .center()
        .size(38.0, 28.0)
        .role("switch")
        .checked(on)
        .label("keep prices up to date from models.dev")
        .help(if on { "asks once a day, sooner for a new model" } else { "off: asks only when you do" })
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State| s.toggle_keep_prices())
        .child(track.child(knob));
    stat("prices", row().items_center().gap(8.0).child(value("models.dev".into())).child(switch), label, act)
}

fn stats(s: &State, page: &SourcesPage, tight: bool) -> El {
    let ui = &s.settings;
    let export = |label: &'static str, format: Format| {
        value(label.into())
            .key(format!("settings/export/{label}"))
            .hover_brightness(0.8)
            .cursor(Cursor::Pointer)
            .role("button")
            .label(format!("export every call as {label}"))
            .on_press(move |s: &mut State| s.export_calls(format))
    };
    let (label, done) = match &ui.export {
        None => ("export every call".to_string(), None),
        Some(Export::Writing(n)) => (format!("{} of {}", format::grouped(*n as i64), format::grouped(page.calls)), None),
        Some(Export::Done(path)) => (path.file_name().unwrap_or_default().to_string_lossy().to_string(), Some(show("export", path, tight))),
        Some(Export::Failed(e)) => (format!("couldn't write it: {e}"), None),
    };
    let since = page.since.map(|t| format!("calls kept since {}", format::long_date(&day(t)))).unwrap_or_else(|| "calls kept".into());
    let mut line = row()
        .px(GUTTER)
        .pt(34.0)
        .w_full()
        .items_start()
        .justify_between()
        .flex_wrap()
        .gaps(if tight { 24.0 } else { 40.0 }, 20.0)
        .child(stat("calls", value(format::grouped(page.calls)), since, None))
        .child(stat("database", value(bytes(page.bytes)), "database".into(), Some(show("database", &page.database, tight))))
        .child(match &page.copy {
            Some((path, at)) => stat("copy", value(date(*at)), "weekly copy".into(), Some(show("copy", path, tight))),
            None => stat("copy", value("–".into()), "weekly copy".into(), None),
        })
        .child(stat("export", row().gap(18.0).child(export("csv", Format::Csv)).child(export("json", Format::Json)), label, done));
    line = line.child(prices(s, page));
    if let Some(at) = page.tt1 {
        let (label, again) = match (&ui.bringing, &ui.brought) {
            (Some(_), _) => ("bringing over…".to_string(), false),
            (None, Some(Ok(0))) => ("nothing new to bring over".into(), true),
            (None, Some(Ok(n))) => (format!("{} brought over", plural(*n, "call", "calls")), true),
            (None, Some(Err(e))) => (e.clone(), true),
            (None, None) if at > 0 => (format!("brought over {}", date(at)), true),
            (None, None) => ("not brought over yet".into(), true),
        };
        let act = again.then(|| {
            let says = if at > 0 { "bring over again" } else { "bring over" };
            link("settings/bring-over".into(), says.into()).on_press(|s: &mut State| s.bring_over())
        });
        line = line.child(stat("tt1", value("tokentrail 1".into()), label, act));
    }
    line
}

fn day(ms: i64) -> String {
    use tt_core::pages::model_names::{day_date, local_day};
    day_date(local_day(ms))
}

/// "76.2 MB", as Finder counts.
fn bytes(n: u64) -> String {
    match n as f64 {
        n if n >= 1e9 => format!("{:.2} GB", n / 1e9),
        n if n >= 1e6 => format!("{:.1} MB", n / 1e6),
        n => format!("{:.0} KB", n / 1e3),
    }
}

// ── harnesses ───────────────────────────────────────────────────────────

fn columns(narrow: bool) -> [GridTrack; 7] {
    let [name, trend, calls, since, last, result] =
        if narrow { [166.0, 124.0, 54.0, 58.0, 60.0, 60.0] } else { [188.0, 150.0, 76.0, 84.0, 84.0, 72.0] };
    [
        GridTrack::fixed(name),
        GridTrack::new(0.0, 1.0),
        GridTrack::new(trend, if narrow { 0.0 } else { 0.6 }),
        GridTrack::fixed(calls),
        GridTrack::fixed(since),
        GridTrack::fixed(last),
        GridTrack::fixed(result),
    ]
}

fn harnesses(s: &State, page: &SourcesPage, narrow: bool) -> El {
    let ui = &s.settings;
    let head = |label: &str, align: Align| text(label.to_string()).font(theme::LABEL).color(theme::axis()).align(align).w_full();
    let sync = if ui.sync.is_some() {
        text("reading…").font(theme::LABEL).color(theme::live())
    } else {
        link("settings/sync".into(), "sync now".into()).on_press(|s: &mut State| s.sync_now())
    };
    let heads = row()
        .w_full()
        .h(30.0)
        .px(12.0)
        .items_center()
        .grid_columns(&columns(narrow))
        .gap(if narrow { 12.0 } else { 18.0 })
        .child(head("harness", Align::Start))
        .child(head("reads", Align::Start))
        .child(head("last 90 days", Align::Start))
        .child(head("calls", Align::End))
        .child(head("since", Align::End))
        .child(head("last call", Align::End))
        .child(row().justify_end().child(sync));
    let mut rows = scroller("settings/harnesses").grow(1.0).pb(44.0);
    for h in &page.harnesses {
        for (i, place) in h.places.iter().enumerate() {
            rows = rows.child(harness_row(s, h, place, i == 0, narrow));
        }
    }
    col().px(GUTTER - 12.0).pt(28.0).grow(1.0).min_h(0.0).child(heads).child(rows)
}

fn harness_row(s: &State, h: &Harness, place: &Place, first: bool, narrow: bool) -> El {
    let now = jiff::Timestamp::now().as_millisecond();
    let ui = &s.settings;
    let color = theme::source_color(&h.source);
    // A harness read from two folders keeps one count, beside the first.
    let kept = h.kept.as_ref().filter(|_| first);
    let dot = el().size(8.0, 8.0).radius(4.0);
    let dot = if place.found { dot.fill(color).drop_shadow(0.0, 0.0, 9.0, color) } else { dot.border(1.5, Color::srgb(0x5a5a5a)) };
    let mut name = row().min_w(0.0).items_center().gap(11.0).child(dot).child(
        text(place.name.clone())
            .font(theme::ROW_NAME)
            .color(if place.found { theme::source_text(&h.source) } else { theme::axis() })
            .nowrap(),
    );
    if let Some(k) = kept.filter(|k| k.estimated >= 0.005) {
        name = name.child(text(format!("{} est.", format::percent(k.estimated))).font(theme::TAG).color(theme::axis()).nowrap());
    }
    let mut path = text(display_path(&place.path)).font(theme::MONO_SM).color(theme::axis()).truncate_middle().min_w(0.0);
    if place.found {
        let at = place.path.clone();
        path = path
            .key(format!("settings/reads/{}", place.path))
            .hover_brightness(1.6)
            .cursor(Cursor::Pointer)
            .role("button")
            .help("show in finder")
            .on_press(move |_: &mut State, tx: &mut Tx| super::reveal(&at, tx));
    } else {
        path = path.color(Color::srgb(0x666666));
    }
    let blank = |shown: Option<String>| shown.unwrap_or_else(|| if first { "–".into() } else { String::new() });
    let pass = ui.pass.stats.iter().find(|(source, _)| *source == h.source).map(|(_, r)| r).filter(|_| ui.synced && first);
    let (got, got_color) = match pass {
        _ if !place.found => ("not here".to_string(), theme::axis()),
        Some(Ok(0)) => ("·".into(), theme::axis()),
        Some(Ok(n)) => (format!("+{}", format::grouped(*n as i64)), theme::gain()),
        Some(Err(_)) => ("failed".into(), Color::srgb(0xff5c5c)),
        None => (String::new(), theme::axis()),
    };
    let mut result = mono(got, got_color);
    if let Some(Err(e)) = pass {
        result = result.key(format!("settings/failed/{}", h.source)).help(e.clone());
    }
    row()
        .key(format!("settings/harness/{}", place.name))
        .w_full()
        .h(36.0)
        .px(12.0)
        .radius(12.0)
        .items_center()
        .grid_columns(&columns(narrow))
        .gap(if narrow { 12.0 } else { 18.0 })
        .hover_fill(Color::WHITE.alpha(0.04))
        .child(name)
        .child(path)
        .child(match kept {
            Some(k) => trend(k, if place.found { color } else { Color::srgb(0x5a5a5a) }),
            None if !first && place.found => {
                text(format!("counted with {}", h.places[0].name)).font(theme::LABEL).color(theme::axis()).nowrap()
            }
            None => el(),
        })
        .child(mono(blank(kept.map(|k| format::grouped(k.calls))), theme::text()))
        .child(mono(blank(kept.map(|k| when(k.first, now))), theme::dim()))
        .child(mono(blank(kept.map(|k| when(k.last, now))), theme::dim()))
        .child(result)
}

/// A harness's last 90 days, a bar for each day it was used.
fn trend(kept: &Kept, color: Color) -> El {
    const H: f32 = 22.0;
    let top = kept.trend.iter().copied().max().unwrap_or(0).max(1) as f32;
    let mut shape = Shape::new();
    for (d, &v) in kept.trend.iter().enumerate().filter(|(_, v)| **v > 0) {
        let h = 2.0 + (H - 2.0) * (v as f32 / top).sqrt();
        shape = shape.rect([d as f32 * 10.0 + 1.4, H - h, 7.2, h], color);
    }
    theme::glow(canvas(shape.view_box(TREND_DAYS as f32 * 10.0, H)).w_full().max_w(320.0).h(H), color.alpha(0.4), 4.0)
}
