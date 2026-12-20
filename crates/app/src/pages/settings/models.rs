//! Model names: every model as it is shown, with the raw names under it. Tick
//! two to merge them, open one to rename, split or hide it, or let a raw name
//! go.

use rune::{Align, Anim, Color, Cursor, Drag, El, GridTrack, Phase, PointerEvent, Shape, Transition, Tx, canvas, col, el, row, text, text_input};
use tt_core::families;
use tt_core::names::Stretch;
use tt_core::pages::model_names::{NamesPage, RawName, ShownModel, day_start, local_day};
use tt_core::pricing::{By, Rates};

use super::*;
use crate::motion;
use crate::settings::{SplitUi, date};
use crate::shell::nav_word;
use crate::widgets::marks::Tints;

/// Models coloured as on the Models page: by family, the unbranded by rank.
fn tints(page: &NamesPage) -> Tints<'_> {
    Tints::new(page.models.iter().filter(|m| !m.hidden).map(|m| m.name.as_str()))
}

pub fn wash(s: &State) -> Option<Color> {
    let ui = &s.settings;
    let page = ui.names.as_deref()?;
    let name = if ui.models.merging() { ui.into.text.trim().to_string() } else { ui.open_model()?.name.clone() };
    Some(tints(page).color(&name))
}

pub fn summary(page: &NamesPage) -> String {
    let shown = page.models.iter().filter(|m| !m.hidden).count();
    format!("{} · {}", plural(shown, "model", "models"), plural(page.usage.raws.len(), "raw name", "raw names"))
}

pub fn view(s: &State, frame: Frame) -> El {
    let ui = &s.settings;
    let Some(page) = ui.names.as_deref() else { return el() };
    let tints = tints(page);
    let pane = if ui.models.merging() {
        merge(s, page, &tints, frame)
    } else if ui.models.pane == Pane::Offers && !page.suggestions.is_empty() {
        offers(page, &tints, frame)
    } else {
        match (ui.open_model(), &ui.split) {
            (Some(m), Some(split)) => split_pane(page, m, split, tints.color(&m.name), frame),
            (Some(m), None) => model(s, page, m, tints.color(&m.name), frame),
            (None, _) => col().child(text("no calls yet").font(theme::BODY).color(theme::dim())),
        }
    };
    two_sides(frame, list(s, page, &tints).view(frame, None), pane)
}

fn list<'a>(s: &'a State, page: &NamesPage, tints: &Tints) -> List<'a> {
    let ui = &s.settings;
    let now = jiff::Timestamp::now().as_millisecond();
    let hidden = ui.models.show == Show::Hidden;
    let typed = ui.models.search.text.trim().to_lowercase();
    let found = |m: &ShownModel| m.name.to_lowercase().contains(&typed) || m.raws.iter().any(|r| r.raw.to_lowercase().contains(&typed));
    let mut models: Vec<&ShownModel> = page.models.iter().filter(|m| m.hidden == hidden && (typed.is_empty() || found(m))).collect();
    // They come most tokens first, and every sort is stable over that.
    match ui.models.order {
        Order::Tokens => {}
        Order::Name => models.sort_by_key(|m| m.name.to_lowercase()),
        Order::Count => models.sort_by_key(|m| std::cmp::Reverse(m.raws.len())),
        Order::When => models.sort_by_key(|m| std::cmp::Reverse(m.first)),
    }
    let open = ui.open_model().map(|m| m.name.as_str());
    let n_hidden = page.models.iter().filter(|m| m.hidden).count();
    List {
        tab: Tab::Models,
        ui: &ui.models,
        shows: vec![(Show::All, page.models.len() - n_hidden), (Show::Hidden, n_hidden)],
        hint: "find a model or raw name",
        heads: ["shown as", "names", "first seen"],
        row_h: 34.0,
        waiting: (!page.suggestions.is_empty()).then(|| plural(page.suggestions.len(), "suggestion", "suggestions")),
        items: models
            .into_iter()
            .map(|m| Item {
                id: m.name.clone(),
                name: m.name.clone(),
                path: None,
                color: if m.hidden { Color::srgb(0x5a5a5a) } else { tints.color(&m.name) },
                solid: !m.hidden,
                can_tick: !m.hidden,
                dim: m.hidden,
                count: if m.raws.len() > 1 { m.raws.len().to_string() } else { String::new() },
                when: when(m.first, now),
                tokens: m.tokens,
                current: open == Some(m.name.as_str()),
            })
            .collect(),
    }
}

// ── one model ───────────────────────────────────────────────────────────

/// What a model's calls are priced at and whose price that is. A longer
/// prompt's price, where it has one, is a hover away.
fn price(page: &NamesPage, m: &ShownModel) -> El {
    let rates = |r: &Rates| {
        let cached = r.cache_read.map(|read| format!(" · {} cached", format::rate(read))).unwrap_or_default();
        format!("{} in{cached} · {} out", format::rate(r.input), format::rate(r.output))
    };
    let Some(p) = page.price(m) else { return sub("no list price known".into()).key("settings/price").mt(4.0) };
    let whose = match (p.exact, p.by) {
        (true, By::ModelsDev) => "from models.dev",
        (true, By::File) => "from tokentrail",
        (false, _) => "closest known price",
    };
    let mut line = row()
        .key("settings/price")
        .w_full()
        .mt(4.0)
        .child(text(rates(&p.price.rates)).font(theme::CAPTION).color(theme::soft()).nowrap())
        .child(sub(format!(" per 1M tokens · {whose}")));
    if !p.price.long.is_empty() {
        let long = p.price.long.iter().map(|l| format!("over {} of prompt: {}", format::tokens(l.over as i64), rates(&l.rates)));
        line = line.help(long.collect::<Vec<_>>().join("\n"));
    }
    line
}

fn model(s: &State, page: &NamesPage, m: &ShownModel, color: Color, frame: Frame) -> El {
    let ui = &s.settings;
    let now = jiff::Timestamp::now().as_millisecond();
    let name = m.name.clone();
    let about = row()
        .w_full()
        .mt(6.0)
        .child(text(families::family_for(&m.name)).font(theme::CAPTION).color(lit(color)).nowrap())
        .child(sub(format!(
            "{} · {} tokens · {} calls · {} – {}",
            if m.hidden { " · hidden" } else { "" },
            format::tokens(m.tokens),
            format::grouped(m.calls),
            when(m.first, now),
            when(m.last, now),
        )));
    let about = col().w_full().child(about).child(price(page, m));
    let mut pane = col().key("settings/model");
    if let Some(edit) = &ui.rename {
        pane = pane
            .child(
                text_input(edit, theme::PANE_TITLE)
                    .key(crate::settings::RENAME)
                    .label("new name")
                    .color(theme::bright())
                    .text_shadow(0.0, 0.0, 22.0, Color::WHITE.alpha(0.45))
                    .single_line()
                    .caret_blink(false)
                    .w_full()
                    .h(44.0)
                    .on_edit(|s: &mut State| s.settings.rename.get_or_insert_default())
                    .on_submit(|s: &mut State, tx: &mut Tx| s.save_rename(tx)),
            )
            .child(about)
            .child(
                row()
                    .mt(20.0)
                    .gap(8.0)
                    .child(commit("settings/rename/save", "save name".into(), !edit.text.trim().is_empty(), |s, tx| s.save_rename(tx)))
                    .child(button("settings/rename/cancel", None, "cancel").on_press(|s: &mut State| s.settings_escape())),
            );
    } else {
        let mut acts = row().key("settings/acts").flex_wrap().gap(8.0).mt(20.0);
        if m.hidden {
            acts = acts.child(button("settings/unhide", Some(Act::Show), "show again").on_press(move |s: &mut State, tx: &mut Tx| s.unhide_model(&name, tx)));
        } else {
            let (a, b, c) = (name.clone(), name.clone(), name.clone());
            let cut = m.raws.iter().find(|r| r.dated()).or(m.raws.first()).map(|r| r.raw.clone()).unwrap_or_default();
            acts = acts
                .child(button("settings/merge-with", Some(Act::Merge), "merge with…").on_press(move |s: &mut State, tx: &mut Tx| s.settings_merge_with(&a, tx)))
                .child(button("settings/start-rename", Some(Act::Rename), "rename").on_press(move |s: &mut State, tx: &mut Tx| s.start_rename(&b, tx)))
                .child(button("settings/start-split", Some(Act::Split), "split by date").on_press(move |s: &mut State| s.start_split(&cut)))
                .child(button("settings/hide", Some(Act::Hide), "hide").on_press(move |s: &mut State| s.hide_model(&c)));
        }
        let mut head = title(&m.name);
        if !m.hidden {
            let name = m.name.clone();
            head = head.key("settings/title").cursor(Cursor::Text).help("rename").on_press(move |s: &mut State, tx: &mut Tx| s.start_rename(&name, tx));
        }
        pane = pane.child(head).child(about).child(acts);
    }
    let names = if m.raws.len() > 1 { format!("{} names shown as this", m.raws.len()) } else { "one name".into() };
    let wide = frame.pane >= 500.0;
    pane.child(text(names).font(theme::CAPTION).color(theme::dim()).mt(34.0))
        .child(shares(m, color, ui.raw_hover))
        .child(
            lines("settings/raws", frame.pane)
                .grow(1.0)
                .pb(44.0)
                .children(m.raws.iter().enumerate().map(|(i, r)| raw_row(m, i, r, now, wide))),
        )
}

/// Each raw name's part of the model in shades of its colour; the one under
/// the pointer in white.
fn shares(m: &ShownModel, color: Color, hover: Option<usize>) -> El {
    const SHADES: [f32; 6] = [0.06, 0.3, 0.5, 0.66, 0.78, 0.88];
    let total = m.tokens.max(1) as f32;
    row().w_full().h(6.0).gap(2.0).mt(12.0).mb(8.0).drop_shadow(0.0, 0.0, 7.0, color.alpha(0.5)).children(m.raws.iter().enumerate().map(|(i, r)| {
        let shade = if hover == Some(i) {
            Color::WHITE
        } else if m.hidden {
            Color::srgb(0x4a4a4a)
        } else {
            color.mix(Color::WHITE, SHADES[i.min(5)])
        };
        el().grow((r.tokens as f32 / total).max(0.004)).min_w(3.0).h(6.0).radius(3.0).fill(shade)
    }))
}

fn raw_row(m: &ShownModel, i: usize, r: &RawName, now: i64, wide: bool) -> El {
    let key = format!("settings/raw/{}/{}", r.raw, r.from.unwrap_or(0));
    let mut name = row()
        .min_w(0.0)
        .items_center()
        .gap(12.0)
        .pr(12.0)
        .child(text(r.raw.clone()).font(theme::MONO_SM).color(Color::srgb(0xd6d6d6)).truncate().min_w(0.0));
    if let Some(span) = span(r.from, r.until) {
        name = name.child(text(span).font(theme::MONO_XS).color(theme::axis()).nowrap());
    }
    let sources = r.sources.iter().map(|s| theme::source_label(s)).collect::<Vec<_>>().join(", ");
    let mut columns = vec![GridTrack::new(0.0, 1.0)];
    if wide {
        columns.push(GridTrack::fixed(150.0));
    }
    columns.extend([64.0, 72.0, 30.0].map(GridTrack::fixed));
    let mut line = line(key.clone(), &columns)
        .on_hover_change(move |s: &mut State, inside, _tx| {
            let hover = &mut s.settings.raw_hover;
            if inside {
                *hover = Some(i);
            } else if *hover == Some(i) {
                *hover = None;
            }
        })
        .child(name);
    if wide {
        line = line.child(text(sources).font(theme::LABEL).color(theme::dim()).truncate().pr(8.0));
    }
    line = line.child(mono(format::tokens(r.tokens), theme::text())).child(mono(when(r.last, now), theme::axis()));
    // A name that shows as itself, or only for a while, has nothing to leave.
    let free = m.raws.len() > 1 && !r.dated() && r.raw != m.name && !m.hidden;
    if free {
        let raw = r.raw.clone();
        line = line.child(row().justify_end().child(cross(format!("{key}/separate"), format!("separate {raw}")).on_press(move |s: &mut State| s.separate_raw(&raw))));
    }
    line
}

/// "until 4 mar", "4 mar – 9 apr", "from 9 apr"; nothing for all of time.
fn span(from: Option<i64>, until: Option<i64>) -> Option<String> {
    match (from, until) {
        (None, None) => None,
        (None, Some(until)) => Some(format!("until {}", date(until))),
        (Some(from), None) => Some(format!("from {}", date(from))),
        (Some(from), Some(until)) => Some(format!("{} – {}", date(from), date(until))),
    }
}

// ── splitting by date ───────────────────────────────────────────────────

const STRIP_H: f32 = 84.0;
/// How close to a date, in points, the pointer takes hold of it.
const GRAB: f32 = 8.0;

/// A raw name's days as the strip draws them.
struct Strip {
    first: i32,
    days: Vec<i64>,
    /// Where each set date falls: the day, counted from `first`, and the time.
    dates: Vec<(usize, i64)>,
}

impl Strip {
    fn new(page: &NamesPage, raw: &str) -> Option<Self> {
        let (first, days) = page.usage.days(raw)?;
        let last = days.len() as i32 - 1;
        let dates = page
            .names
            .stretches(raw)
            .iter()
            .skip(1)
            .map(|st| ((local_day(st.from) - first).clamp(0, last) as usize, st.from))
            .collect();
        Some(Strip { first, days, dates })
    }

    fn day_at(&self, x: f32, w: f32) -> usize {
        let n = self.days.len();
        ((x / w.max(1.0) * n as f32).floor().max(0.0) as usize).min(n - 1)
    }

    /// The date under the pointer, by its time.
    fn grab(&self, x: f32, w: f32) -> Option<i64> {
        let slot = w / self.days.len() as f32;
        let far = |&(day, _): &(usize, i64)| (day as f32 * slot - x).abs();
        self.dates.iter().copied().min_by(|a, b| far(a).total_cmp(&far(b))).filter(|d| far(d) <= GRAB).map(|d| d.1)
    }

    /// Whether a new date may start on `day`: not the first, nor one taken.
    fn free(&self, day: usize) -> bool {
        day > 0 && day < self.days.len() && self.dates.iter().all(|d| d.0 != day)
    }

    /// Where a date may be dragged: between its neighbours.
    fn bounds(&self, at: i64) -> (usize, usize) {
        let before = self.dates.iter().filter(|d| d.1 < at).map(|d| d.0 + 1).max().unwrap_or(1);
        let after = self.dates.iter().filter(|d| d.1 > at).map(|d| d.0.saturating_sub(1)).min().unwrap_or(self.days.len() - 1);
        (before, after.max(before))
    }

    fn start(&self, day: usize) -> i64 {
        day_start(self.first + day as i32)
    }

    /// The middle of the longest stretch, for "add a date".
    fn middle(&self) -> Option<i64> {
        let mut edges = vec![0];
        edges.extend(self.dates.iter().map(|d| d.0));
        edges.push(self.days.len());
        edges.sort_unstable();
        let longest = edges.windows(2).max_by_key(|w| w[1] - w[0])?;
        let day = (longest[0] + longest[1]) / 2;
        self.free(day).then(|| self.start(day))
    }
}

/// The strip of the name being split, for a handler.
fn strip_of(s: &State) -> Option<Strip> {
    let ui = &s.settings;
    Strip::new(ui.names.as_deref()?, &ui.split.as_ref()?.raw)
}

fn strip_drag(s: &mut State, d: &mut Drag, tx: &mut Tx) {
    let Some(strip) = strip_of(s) else { return };
    match d.phase {
        Phase::Down => {
            let grabbed = strip.grab(d.x, d.w);
            let day = strip.day_at(d.x, d.w);
            if let Some(at) = grabbed {
                if let Some(split) = s.settings.split.as_mut() {
                    split.naming = None;
                    split.drag = Some((at, at));
                }
            } else if strip.free(day) {
                s.add_date(strip.start(day), tx);
            }
        }
        Phase::Move => {
            let Some((at, to)) = s.settings.split.as_mut().and_then(|split| split.drag.as_mut()) else { return };
            let (low, high) = strip.bounds(*at);
            let slot = d.w / strip.days.len() as f32;
            let day = ((d.x / slot).round().max(0.0) as usize).clamp(low, high);
            let held = strip.dates.iter().find(|x| x.1 == *at).map(|x| x.0);
            // Back on its own day it keeps the time it was set to.
            *to = if held == Some(day) { *at } else { strip.start(day) };
        }
        Phase::Up => {
            let Some((at, to)) = s.settings.split.as_mut().and_then(|split| split.drag.take()) else { return };
            if !d.cancelled {
                s.move_date(at, to);
            }
        }
    }
}

fn strip_hover(s: &mut State, e: PointerEvent, _: &mut Tx) {
    let Some(strip) = strip_of(s) else { return };
    let day = strip.day_at(e.x, e.w);
    if let Some(split) = s.settings.split.as_mut() {
        split.over_date = strip.grab(e.x, e.w).is_some();
        split.hover = Some(day);
    }
}

fn split_pane(page: &NamesPage, m: &ShownModel, split: &SplitUi, color: Color, frame: Frame) -> El {
    let mut raws: Vec<&str> = Vec::new();
    for r in &m.raws {
        if !raws.contains(&r.raw.as_str()) {
            raws.push(&r.raw);
        }
    }
    // Everything but the buttons scrolls, so they never leave the window.
    let mut body = roomy("settings/split/body", frame.pane);
    if raws.len() > 1 {
        body = body.child(row().flex_wrap().gap(4.0).mt(10.0).ml(-4.0).children(raws.iter().map(|raw| {
            let pick = raw.to_string();
            nav_word(format!("settings/split/{raw}"), raw, split.raw == *raw, theme::MONO_SM, move |s: &mut State, _: &mut Tx| s.start_split(&pick))
        })));
    } else {
        body = body.child(text(split.raw.clone()).font(theme::MONO_SM).color(theme::dim()).mt(10.0));
    }
    let pane = col().key("settings/split").child(title("split by date"));
    let Some(strip) = Strip::new(page, &split.raw) else { return pane.child(body) };

    // What each stretch is, with a date being dragged where it is now and one
    // being named already in place.
    let mut stretches = page.names.stretches(&split.raw);
    if let Some((at, to)) = split.drag {
        for st in &mut stretches {
            st.from = if st.from == at { to } else { st.from };
            st.until = if st.until == at { to } else { st.until };
        }
    }
    if let Some((at, _)) = &split.naming
        && let Some(i) = stretches.iter().rposition(|st| st.from < *at)
    {
        let until = std::mem::replace(&mut stretches[i].until, *at);
        stretches.insert(i + 1, Stretch { from: *at, until, name: String::new() });
    }
    let n = stretches.len();
    let tone = |i: usize| color.mix(Color::WHITE, [0.05, 0.4, 0.66, 0.82][(n - 1 - i) % 4]);
    let last_day = strip.first + strip.days.len() as i32 - 1;
    let ends = |day: i32| if day == local_day(jiff::Timestamp::now().as_millisecond()) { "today".to_string() } else { date(day_start(day)) };
    body = body.child(strip_view(&strip, &stretches, split, &tone, color)).child(
        row()
            .w_full()
            .justify_between()
            .mt(9.0)
            .child(text(ends(strip.first)).font(theme::MONO_XS).color(theme::axis()))
            .child(text(ends(last_day)).font(theme::MONO_XS).color(theme::axis())),
    );

    let raw_id = page.usage.raws.iter().position(|r| *r == split.raw).map(|i| i as u32);
    let tokens = |st: &Stretch| -> i64 {
        page.usage.uses.iter().filter(|u| Some(u.raw) == raw_id && u.first >= st.from && u.first < st.until).map(|u| u.tokens).sum()
    };
    let naming = split.naming.as_ref().map(|(at, edit)| (*at, edit));
    let mut rows = col().key("settings/split/rows").w(frame.pane + 20.0).ml(-10.0).mt(16.0).pb(8.0);
    for (i, st) in stretches.iter().enumerate() {
        let key = format!("settings/stretch/{}", st.from);
        let from = (i > 0).then_some(st.from);
        let until = (i + 1 < n).then_some(st.until);
        let columns = [GridTrack::fixed(20.0), GridTrack::fixed(if frame.pane < 500.0 { 124.0 } else { 152.0 }), GridTrack::new(0.0, 1.0), GridTrack::fixed(64.0), GridTrack::fixed(30.0)];
        let typing = naming.filter(|(at, _)| *at == st.from && i > 0);
        let name = match typing {
            Some((_, edit)) => {
                let (ground, input) = field(edit, crate::settings::NAMING, "name it, then press return", 28.0, false);
                ground.max_w(250.0).child(
                    input
                        .on_edit(|s: &mut State| match s.settings.split.as_mut().and_then(|split| split.naming.as_mut()) {
                            Some((_, edit)) => edit,
                            // The field is only there while a date is named.
                            None => &mut s.settings.into,
                        })
                        .on_submit(|s: &mut State, _: &mut Tx| s.name_date()),
                )
            }
            None => row().min_w(0.0).child(text(st.name.clone()).font(theme::ROW_NAME).color(Color::srgb(0xececec)).truncate()),
        };
        let mut line = line(key.clone(), &columns)
            .child(el().size(8.0, 8.0).radius(2.0).fill(tone(i)))
            .child(text(span(from, until).unwrap_or_else(|| "all along".into())).font(theme::MONO_SM).color(theme::dim()).nowrap())
            .child(name)
            .child(mono(format::tokens(tokens(st)), theme::text()));
        if i > 0 {
            let at = st.from;
            let drop = cross(format!("{key}/drop"), "remove this date".into());
            line = line.child(row().justify_end().child(match typing {
                Some(_) => drop.on_press(|s: &mut State| s.settings_escape()),
                None => drop.on_press(move |s: &mut State| s.drop_date(at)),
            }));
        }
        rows = rows.child(line);
    }
    let mut buttons = row().mt(16.0).mb(24.0).gap(8.0);
    buttons = match naming {
        Some((_, edit)) => buttons
            .child(commit("settings/split/name", "save name".into(), !edit.text.trim().is_empty(), |s, _| s.name_date()))
            .child(button("settings/split/cancel", None, "cancel").on_press(|s: &mut State| s.settings_escape())),
        None => {
            let buttons = buttons.child(commit("settings/split/done", "done".into(), true, |s, _| s.settings.split = None));
            match strip.middle() {
                Some(at) => buttons.child(button("settings/split/add", None, "add a date").on_press(move |s: &mut State, tx: &mut Tx| s.add_date(at, tx))),
                None => buttons,
            }
        }
    };
    pane.child(body.child(rows)).child(buttons)
}

/// The name's days as bars, coloured by what it is shown as, with a bead at
/// each date. Press a day to split there; drag a bead to move it.
fn strip_view(strip: &Strip, stretches: &[Stretch], split: &SplitUi, tone: &dyn Fn(usize) -> Color, color: Color) -> El {
    const SLOT: f32 = 10.0;
    let n = strip.days.len();
    let top = strip.days.iter().copied().max().unwrap_or(0).max(1) as f32;
    let day_of = |ts: i64| local_day(ts) - strip.first;
    let mut shape = Shape::new();
    for (d, &v) in strip.days.iter().enumerate().filter(|(_, v)| **v > 0) {
        let i = stretches.iter().rposition(|st| day_of(st.from) <= d as i32).unwrap_or(0);
        let h = (STRIP_H * (v as f32 / top).sqrt()).max(2.0);
        shape = shape.rect([d as f32 * SLOT + SLOT * 0.12, STRIP_H - h, SLOT * 0.76, h], tone(i));
    }
    let at = |day: i32| (day as f32 / n as f32).clamp(0.0, 1.0);
    let mut view = el()
        .key("settings/strip")
        .w_full()
        .h(STRIP_H)
        .mt(44.0)
        .cursor(if split.over_date || split.drag.is_some() { Cursor::ResizeEw } else { Cursor::Pointer })
        .on_pointer_move_local(strip_hover)
        .on_hover_change(|s: &mut State, inside, _tx| {
            if let (false, Some(split)) = (inside, s.settings.split.as_mut()) {
                split.hover = None;
                split.over_date = false;
            }
        })
        .on_drag(strip_drag)
        .child(theme::glow(canvas(shape.view_box(n as f32 * SLOT, STRIP_H)).w_full().h(STRIP_H), color.alpha(0.5), 5.0));
    for st in stretches.iter().skip(1) {
        view = view.child(
            el().key(format!("settings/bead/{}", st.name))
                .absolute_frac(at(day_of(st.from)), 0.0)
                .h(STRIP_H)
                .w(1.0)
                .fill(Color::WHITE.alpha(0.6))
                .child(el().absolute(-4.0, -7.0).size(9.0, 9.0).radius(1.0).fill(Color::WHITE).rotate(std::f32::consts::FRAC_PI_4).drop_shadow(0.0, 0.0, 10.0, Color::WHITE.alpha(0.8))),
        );
    }
    let says = match (split.drag, split.hover) {
        (Some((_, to)), _) => Some((day_of(to), date(to), false)),
        (None, Some(_)) if split.naming.is_some() => None,
        (None, Some(day)) if split.over_date => Some((day as i32, "drag to move".into(), false)),
        (None, Some(day)) if strip.free(day) => Some((day as i32, format!("split at {}", date(strip.start(day))), true)),
        _ => None,
    };
    if let Some((day, says, ghost)) = says {
        let x = at(day);
        if ghost {
            view = view.child(el().key("settings/strip/ghost").instant_changes().absolute_frac(x, 0.0).w(1.0).h(STRIP_H).fill(Color::WHITE.alpha(0.5)));
        }
        view = view.child(
            row()
                .key("settings/strip/tip")
                .absolute_frac(x, 0.0)
                .ml(-80.0)
                .mt(-42.0)
                .w(160.0)
                .justify_center()
                .instant_changes()
                .transition(Transition::opacity())
                .transition_motion(motion::TIP_IN, Anim::INSTANT)
                .child(
                    text(says)
                        .font(theme::LABEL)
                        .color(theme::bright())
                        .align(Align::Center)
                        .nowrap()
                        .px(12.0)
                        .py(7.0)
                        .radius(10.0)
                        .fill(Color::srgba(0x0e0e0ed6))
                        .backdrop_blur(14.0)
                        .drop_shadow(0.0, 0.0, 18.0, Color::BLACK),
                ),
        );
    }
    view
}

// ── merging and suggestions ─────────────────────────────────────────────

fn merge(s: &State, page: &NamesPage, tints: &Tints, frame: Frame) -> El {
    let ui = &s.settings;
    let into = ui.into.text.trim();
    let picks: Vec<Pick> = ui
        .models
        .picks
        .iter()
        .filter_map(|name| page.model(name))
        .map(|m| Pick { id: m.name.clone(), name: m.name.clone(), color: tints.color(&m.name), tokens: m.tokens, kept: m.name == into })
        .collect();
    let shown = row()
        .items_center()
        .fill(Color::WHITE.alpha(if ui.into.focused { 0.11 } else { 0.07 }))
        .child(
            text_input(&ui.into, theme::PANE_NAME)
                .key("settings/merge/into")
                .label("shown as")
                .color(lit(tints.color(into)))
                .placeholder("a name", theme::axis())
                .single_line()
                .caret_blink(false)
                .w_full()
                .on_edit(|s: &mut State| &mut s.settings.into)
                .on_submit(|s: &mut State, tx: &mut Tx| s.merge_models(tx)),
        );
    merge_pane("model", &picks, shown, !into.is_empty(), frame, |s, name| s.settings.choose_name(name), |s, tx| s.merge_models(tx))
}

fn offers(page: &NamesPage, tints: &Tints, frame: Frame) -> El {
    let now = jiff::Timestamp::now().as_millisecond();
    let all = (page.suggestions.len() > 1).then(|| {
        let items = page.suggestions.clone();
        commit("settings/offers/all", format!("accept all {}", items.len()), true, move |s, tx| s.answer_names(items.clone(), true, tx))
    });
    let rows = page
        .suggestions
        .iter()
        .map(|o| {
            let about = page.model(&o.name).map(|m| {
                let through = m.raws.first().and_then(|r| r.sources.first()).map_or("", |s| theme::source_label(s));
                format!("{} calls · {through} · {}", format::grouped(m.calls), when(m.last, now))
            });
            let (yes, no) = (o.clone(), o.clone());
            offered(
                Offered {
                    key: format!("settings/offer/{}", o.name),
                    what: o.name.clone(),
                    about: about.unwrap_or_default(),
                    to: o.into.clone().unwrap_or_else(|| "not a model?".into()),
                    color: o.into.as_deref().map(|into| tints.color(into)),
                    yes: if o.into.is_some() { "merge" } else { "hide" },
                    no: if o.into.is_some() { "keep apart" } else { "keep" },
                },
                frame.pane,
                move |s, tx| s.answer_names(vec![yes.clone()], true, tx),
                move |s, tx| s.answer_names(vec![no.clone()], false, tx),
            )
        })
        .collect();
    let (twins, strays) = (page.suggestions.iter().any(|o| o.into.is_some()), page.suggestions.iter().any(|o| o.into.is_none()));
    let about = match (twins, strays) {
        (true, false) => "these look like other names for models you have",
        (true, true) => "these look like models you have, or aren't models",
        _ => "these don't look like models",
    };
    offers_pane(&plural(page.suggestions.len(), "suggestion", "suggestions"), Some(about), all, rows, frame.pane)
}
