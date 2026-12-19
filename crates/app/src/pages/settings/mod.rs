//! Settings: how models are named, how folders make projects, and where the
//! calls come from. Models and projects share one shape: a list on the left
//! to look through, tick and open, and on the right whatever was picked, with
//! every action on it as a button that says what it does.

mod models;
mod projects;
mod sources;

use std::f32::consts::PI;

use rune::{Align, Color, Cursor, Cx, El, GridTrack, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input};

use crate::format;
use crate::pages::overview::waiting;
use crate::settings::{self, ListUi, Order, Pane, Show, Tab};
use crate::shell::{nav_word_with, rise};
use crate::state::State;
use crate::theme::{self, GUTTER};
use crate::widgets::glyphs::{self, Act};

/// The colour the page washes its corner in: whatever is open.
pub fn wash(s: &State) -> Option<Color> {
    if s.page != crate::state::Page::Settings {
        return None;
    }
    match s.settings.tab {
        Tab::Models => models::wash(s),
        Tab::Projects => projects::wash(s),
        Tab::Sources => Some(theme::source_color("claude_code")),
    }
}

/// How the window's width is shared out.
#[derive(Clone, Copy)]
struct Frame {
    list: f32,
    gap: f32,
    pane: f32,
}

impl Frame {
    fn new(window: f32) -> Self {
        let inner = (window - 2.0 * GUTTER).max(700.0);
        let list = (inner * 0.43).clamp(400.0, 720.0);
        let gap = (inner * 0.065).clamp(36.0, 110.0);
        Frame { list, gap, pane: inner - list - gap }
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let ui = &s.settings;
    let frame = Frame::new(cx.window_size().0);
    let ready = match ui.tab {
        Tab::Models => ui.names.is_some(),
        Tab::Projects => ui.folders.is_some(),
        Tab::Sources => ui.sources.is_some(),
    };
    let body = if !ready {
        match &ui.error {
            Some(e) => col()
                .key(format!("settings/{}/error", ui.tab.label()))
                .px(GUTTER)
                .pt(40.0)
                .child(text(format!("couldn't read your history: {e}")).font(theme::BODY).color(theme::dim())),
            None => waiting(s).key(format!("settings/{}/waiting", ui.tab.label())),
        }
    } else {
        match ui.tab {
            Tab::Models => models::view(s, frame),
            Tab::Projects => projects::view(s, frame),
            Tab::Sources => sources::view(s, frame),
        }
        .key(format!("settings/{}", ui.tab.label()))
    };
    let mut page = col()
        .key("settings")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(rise(head(s), 0))
        .child(rise(body.w_full().grow(1.0).min_h(0.0), 1));
    if let Some(toast) = &ui.toast {
        page = page.child(message(&toast.text));
    }
    page
}

fn head(s: &State) -> El {
    let ui = &s.settings;
    let sub = match ui.tab {
        Tab::Models => ui.names.as_deref().map(models::summary),
        Tab::Projects => ui.folders.as_deref().map(projects::summary),
        Tab::Sources => ui.sources.as_deref().map(sources::summary),
    };
    let tabs = row().gap(12.0).mr(-8.0).children(Tab::ALL.map(|tab| {
        let n = ui.waiting(tab);
        let waits = (n > 0).then(|| {
            text(n.to_string()).font(theme::MONO_XS).color(theme::live()).text_shadow(0.0, 0.0, 8.0, theme::live().alpha(0.7))
        });
        nav_word_with(format!("settings/tab/{}", tab.label()), tab.label(), waits, ui.tab == tab, theme::NAV, move |s: &mut State, _: &mut Tx| {
            s.settings_tab(tab)
        })
    }));
    row()
        .key("settings/head")
        .w_full()
        .px(GUTTER)
        .pt(36.0)
        .items_end()
        .justify_between()
        .gap(40.0)
        .child(
            col()
                .child(
                    text("settings")
                        .font(theme::TITLE)
                        .color(theme::bright())
                        .text_shadow(0.0, 0.0, 40.0, Color::WHITE.alpha(0.14)),
                )
                .child(text(sub.unwrap_or_default()).font(theme::CAPTION).color(theme::soft()).mt(10.0)),
        )
        .child(tabs)
}

/// What just happened, with the way back from it.
fn message(says: &str) -> El {
    row().key("settings/message").pin(Some(0.0), None, Some(0.0), Some(26.0)).justify_center().child(
        row()
            .items_center()
            .gap(16.0)
            .pl(20.0)
            .pr(8.0)
            .py(8.0)
            .radius(24.0)
            .max_w(720.0)
            .fill(Color::srgba(0x0e0e0ed6))
            .backdrop_blur(14.0)
            .drop_shadow(0.0, 0.0, 44.0, Color::BLACK)
            .role("status")
            .child(text(says.to_string()).font(theme::CAPTION).color(Color::srgb(0xd6d6d6)).truncate().min_w(0.0))
            .child(small("settings/undo".into(), "undo", false).on_press(|s: &mut State, tx: &mut Tx| s.undo_settings(tx))),
    )
}

// ── pieces ──────────────────────────────────────────────────────────────

/// An action: a button that looks like one, with its glyph.
fn button(key: &str, icon: Option<Act>, label: &str) -> El {
    let mut b = row()
        .key(key.to_string())
        .h(32.0)
        .pl(if icon.is_some() { 12.0 } else { 14.0 })
        .pr(14.0)
        .gap(8.0)
        .radius(16.0)
        .items_center()
        .fill(Color::WHITE.alpha(0.075))
        .hover_fill(Color::WHITE.alpha(0.15))
        .cursor(Cursor::Pointer)
        .role("button")
        .label(label.to_string());
    if let Some(icon) = icon {
        b = b.child(glyphs::act(icon, Color::srgb(0xb4b4b4)));
    }
    b.child(text(label.to_string()).font(theme::CAPTION).color(theme::text()).nowrap())
}

/// The button that commits: white, and the only one on screen. `on` is
/// whether there is anything to commit yet.
fn commit(key: &str, label: String, on: bool, run: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let b = row().key(key.to_string()).h(32.0).px(18.0).radius(16.0).items_center().role("button").label(label.clone());
    let word = text(label).font(theme::COMMIT).nowrap();
    if !on {
        return b.fill(Color::WHITE.alpha(0.05)).child(word.color(Color::srgb(0x707070)));
    }
    b.fill(Color::WHITE)
        .drop_shadow(0.0, 0.0, 22.0, Color::WHITE.alpha(0.28))
        .cursor(Cursor::Pointer)
        .on_press(run)
        .child(word.color(Color::BLACK))
}

/// A smaller button, for answers side by side; the quiet one is the "no".
fn small(key: String, label: &str, quiet: bool) -> El {
    row()
        .key(key)
        .h(28.0)
        .px(12.0)
        .radius(14.0)
        .items_center()
        .fill(Color::WHITE.alpha(if quiet { 0.04 } else { 0.1 }))
        .hover_fill(Color::WHITE.alpha(0.16))
        .cursor(Cursor::Pointer)
        .role("button")
        .label(label.to_string())
        .child(text(label.to_string()).font(theme::CAPTION).color(if quiet { theme::soft() } else { theme::text() }).nowrap())
}

/// The round cross at the end of a row; `does` says what it does.
fn cross(key: String, does: String) -> El {
    col()
        .key(key)
        .size(24.0, 24.0)
        .radius(12.0)
        .center()
        .hover_fill(Color::WHITE.alpha(0.12))
        .cursor(Cursor::Pointer)
        .role("button")
        .help(does.clone())
        .label(does)
        .child(glyphs::cross(Color::srgb(0x8a8a8a)))
}

/// Words that act, where a button would be too much.
fn link(key: String, label: String) -> El {
    text(label)
        .key(key)
        .font(theme::LABEL)
        .color(Color::srgb(0xc4c4c4))
        .hover_brightness(1.3)
        .nowrap()
        .cursor(Cursor::Pointer)
        .role("button")
}

/// A field in the void's soft capsule.
fn field(edit: &TextEdit, key: &str, hint: &str, h: f32, mono: bool) -> (El, El) {
    let ground = row()
        .h(h)
        .px(12.0)
        .radius(h / 2.0)
        .items_center()
        .fill(Color::WHITE.alpha(if edit.focused { 0.08 } else { 0.05 }))
        .border(1.0, Color::WHITE.alpha(if edit.focused { 0.14 } else { 0.0 }));
    let input = text_input(edit, if mono { theme::MONO_SM } else { theme::CAPTION })
        .key(key.to_string())
        .label(hint.to_string())
        .color(theme::text())
        .placeholder(hint.to_string(), theme::axis())
        .single_line()
        .caret_blink(false)
        .w_full();
    (ground, input)
}

/// A scrolling column that fades out at its foot.
fn scroller(key: &str) -> El {
    col().key(key.to_string()).w_full().min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).clip_fade(0.0, 0.0, 0.0, 44.0)
}

/// A scrolling column that doesn't fade, with room at its sides for the
/// glows a viewport would cut.
fn roomy(key: &str, pane: f32) -> El {
    col().key(key.to_string()).w(pane + 40.0).shrink().min_h(0.0).ml(-20.0).px(20.0).scroll(ScrollSpec { stick_bottom: false })
}

/// A scrolling column of `line`s, whose ground reaches past the text so the
/// text itself lines up with the heading over it.
fn lines(key: &str, pane: f32) -> El {
    scroller(key).w(pane + 20.0).ml(-10.0)
}

fn title(name: &str) -> El {
    text(name.to_string()).font(theme::PANE_TITLE).color(theme::bright()).truncate().w_full()
}

fn sub(words: String) -> El {
    text(words).font(theme::CAPTION).color(theme::dim()).truncate().min_w(0.0)
}

/// Show a file or folder where it is.
fn reveal(path: &str, tx: &mut Tx) {
    if let Err(e) = tx.reveal_path(path) {
        eprintln!("tokentrail: reveal {path}: {e:?}");
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A day in a list: "today", "4 mar", or "mar 2025" before this year.
fn when(ms: i64, now: i64) -> String {
    let day = format::day_ago(ms, now);
    if day == "today" { day } else { format::day_or_month(ms, now) }
}

/// A colour brought up to read on black: dark inks more than bright ones.
fn lit(c: Color) -> Color {
    c.mix(Color::WHITE, if c.luminance() < 0.15 { 0.4 } else { 0.15 })
}

/// One raw name, folder or date: its cells over a faint hover.
fn line(key: String, columns: &[GridTrack]) -> El {
    row().key(key).w_full().h(34.0).px(10.0).radius(10.0).items_center().grid_columns(columns).hover_fill(Color::WHITE.alpha(0.04))
}

fn mono(shown: String, color: Color) -> El {
    text(shown).font(theme::MONO_SM).color(color).align(Align::End).w_full().nowrap()
}

// ── the list ────────────────────────────────────────────────────────────

struct Item {
    /// What it is known by: a model's name, a project's folder, a rule.
    id: String,
    name: String,
    path: Option<String>,
    color: Color,
    /// Filled and glowing, or only a ring.
    solid: bool,
    can_tick: bool,
    dim: bool,
    count: String,
    when: String,
    tokens: i64,
    /// Whether this is what the right side shows.
    current: bool,
}

struct List<'a> {
    tab: Tab,
    ui: &'a ListUi,
    /// Each view, and how many rows it has.
    shows: Vec<(Show, usize)>,
    hint: &'static str,
    heads: [&'static str; 3],
    row_h: f32,
    /// What waits for an answer, in a few words.
    waiting: Option<String>,
    items: Vec<Item>,
}

fn columns(list: f32) -> [GridTrack; 6] {
    let [count, when, tokens] = if list < 460.0 { [46.0, 72.0, 52.0] } else { [58.0, 82.0, 62.0] };
    [
        GridTrack::fixed(34.0),
        GridTrack::fixed(21.0),
        GridTrack::new(0.0, 1.0),
        GridTrack::fixed(count),
        GridTrack::fixed(when),
        GridTrack::fixed(tokens),
    ]
}

impl List<'_> {
    /// The left side. `add` takes the search's place (a field to add to the
    /// list instead of one to look through it).
    fn view(self, frame: Frame, add: Option<El>) -> El {
        let tab = self.tab;
        let key = settings::list_key(tab);
        let views = row().gap(12.0).children(self.shows.iter().map(|&(show, n)| {
            let count = text(n.to_string()).font(theme::MONO_XS).color(theme::axis());
            nav_word_with(format!("{key}/show/{}", show.label()), show.label(), Some(count), self.ui.show == show, theme::NAV_SM, move |s: &mut State, _: &mut Tx| {
                s.settings_show(show)
            })
        }));
        let mut side = col().w(frame.list).h_full().min_h(0.0);
        let mut top = row().key(format!("{key}/top")).w_full().items_center().justify_between().gap(20.0).child(views.key(format!("{key}/views")));
        if add.is_none() {
            let (ground, input) = field(&self.ui.search, settings::FIND, self.hint, 30.0, false);
            top = top.child(
                ground
                    .key(format!("{key}/search"))
                    .w(frame.list * 0.46)
                    .shrink()
                    .min_w(60.0)
                    .child(input.on_edit(move |s: &mut State| &mut s.settings.list_mut().search)),
            );
        }
        side = side.child(top.h(34.0));
        if let Some(waiting) = self.waiting.as_deref().filter(|_| self.ui.show == Show::All) {
            side = side.child(offers_line(waiting, self.ui.pane == Pane::Offers && !self.ui.merging()));
        }
        let heads = match add {
            Some(add) => add.key(format!("{key}/add")).mt(14.0).mb(10.0),
            None => self.heads(frame.list).key(format!("{key}/heads")),
        };
        let mut rows = scroller(key).grow(1.0).pb(44.0);
        for item in &self.items {
            rows = rows.child(self.row(item, frame.list));
        }
        if self.items.is_empty() {
            let typed = self.ui.search.text.trim();
            let none = if typed.is_empty() { "nothing here".to_string() } else { format!("nothing called “{typed}”") };
            rows = rows.child(text(none).key(format!("{key}/empty")).font(theme::CAPTION).color(theme::axis()).px(12.0).py(18.0));
        }
        side.child(heads).child(rows)
    }

    fn heads(&self, list: f32) -> El {
        let head = |label: &str, order: Order, align: Align| {
            let on = self.ui.order == order;
            text(label.to_string())
                .key(format!("{}/by/{label}", settings::list_key(self.tab)))
                .font(theme::LABEL)
                .color(if on { theme::bright() } else { theme::axis() })
                .align(align)
                .w_full()
                .cursor(Cursor::Pointer)
                .role("button")
                .on_press(move |s: &mut State| s.settings.list_mut().order = order)
        };
        let [name, count, when] = self.heads;
        row()
            .w_full()
            .grid_columns(&columns(list))
            .pl(4.0)
            .pr(12.0)
            .pt(16.0)
            .pb(9.0)
            .child(el())
            .child(el())
            .child(head(name, Order::Name, Align::Start))
            .child(head(count, Order::Count, Align::End))
            .child(head(when, Order::When, Align::End))
            .child(head("tokens", Order::Tokens, Align::End))
    }

    fn row(&self, item: &Item, list: f32) -> El {
        let key = settings::row_key(self.tab, &item.id);
        let picked = self.ui.picks.contains(&item.id);
        let current = item.current && !self.ui.merging() && self.ui.pane == Pane::Open;
        let (id, can_tick) = (item.id.clone(), item.can_tick);
        let mut line = row()
            .key(key.clone())
            .w_full()
            .h(self.row_h)
            .pl(4.0)
            .pr(12.0)
            .radius(12.0)
            .items_center()
            .grid_columns(&columns(list))
            .hover_fill(Color::WHITE.alpha(0.04))
            .cursor(Cursor::Pointer)
            .role("button")
            .label(item.name.clone())
            .on_press(move |s: &mut State| s.settings_row(&id, can_tick));
        if picked {
            line = line.fill(Color::WHITE.alpha(0.07));
        } else if current {
            line = line.linear_gradient(PI / 2.0, [(0.0, item.color.alpha(0.23)), (0.85, item.color.alpha(0.0))]);
        }
        let d = if item.path.is_some() { 10.0 } else { 8.0 };
        let dot = el().size(d, d).radius(d / 2.0);
        let dot = if item.solid { dot.fill(item.color).drop_shadow(0.0, 0.0, 9.0, item.color) } else { dot.border(d * 0.19, item.color) };
        let name_color = if picked || current {
            theme::bright()
        } else if item.dim {
            Color::srgb(0xa0a0a0)
        } else {
            Color::srgb(0xececec)
        };
        let mut name = col().min_w(0.0).pr(10.0).child(text(item.name.clone()).font(theme::ROW_NAME).color(name_color).truncate());
        if let Some(path) = &item.path {
            name = name.child(text(path.clone()).font(theme::MONO_XS).color(theme::axis()).truncate_middle().mt(3.0));
        }
        line.child(if item.can_tick { tick_box(&key, &item.id, picked) } else { el() })
            .child(row().items_center().child(dot))
            .child(name)
            .child(mono(item.count.clone(), theme::dim()))
            .child(mono(item.when.clone(), theme::axis()))
            .child(mono(format::tokens(item.tokens), theme::text()))
    }
}

/// The tick that adds a row to a merge, with room around it to hit.
fn tick_box(key: &str, id: &str, on: bool) -> El {
    let id = id.to_string();
    let mut tick = col().size(15.0, 15.0).radius(5.0).center();
    tick = if on {
        tick.fill(Color::WHITE).drop_shadow(0.0, 0.0, 12.0, Color::WHITE.alpha(0.55)).child(glyphs::tick(Color::BLACK))
    } else {
        tick.border(1.3, Color::srgb(0x6a6a6a)).hover_border(Color::WHITE)
    };
    col()
        .key(format!("{key}/tick"))
        .w(32.0)
        .h_full()
        .center()
        .cursor(Cursor::Pointer)
        .role("checkbox")
        .label(if on { "leave out of the merge" } else { "tick to merge" })
        .on_press(move |s: &mut State| s.settings_tick(&id))
        .child(tick)
}

/// One slim line that says what waits for an answer, and opens it.
fn offers_line(waiting: &str, on: bool) -> El {
    row()
        .key("settings/offers")
        .w_full()
        .h(40.0)
        .mt(14.0)
        .px(14.0)
        .gap(12.0)
        .radius(14.0)
        .items_center()
        .fill(theme::live().alpha(if on { 0.15 } else { 0.07 }))
        .hover_fill(theme::live().alpha(0.15))
        .cursor(Cursor::Pointer)
        .role("button")
        .on_press(|s: &mut State| s.settings_offers())
        .child(theme::glow(crate::shell::dot(6.0, theme::live()), theme::live(), 9.0))
        .child(text(waiting.to_string()).font(theme::CAPTION).color(Color::srgb(0xd6f5e5)).grow(1.0))
        .child(glyphs::chevron(Color::srgb(0xd6f5e5)))
}

/// The list beside whatever is picked.
fn two_sides(frame: Frame, list: El, pane: El) -> El {
    row()
        .px(GUTTER)
        .pt(30.0)
        .gap(frame.gap)
        .items_stretch()
        .child(list)
        .child(pane.w(frame.pane).h_full().min_h(0.0))
}

// ── putting a merge together ────────────────────────────────────────────

struct Pick {
    id: String,
    name: String,
    color: Color,
    tokens: i64,
    /// Whether the merge shows this one's name.
    kept: bool,
}

const PICK_H: f32 = 44.0;

/// Every ticked name running into the one they will share. `into` draws that
/// name; `choose` takes one of the ticked names for it.
fn merge_pane(
    kind: &str,
    picks: &[Pick],
    into: El,
    ready: bool,
    frame: Frame,
    choose: fn(&mut State, &str),
    run: fn(&mut State, &mut Tx),
) -> El {
    let alone = picks.len() < 2;
    let total: i64 = picks.iter().map(|p| p.tokens).sum();
    let names_w = (frame.pane * 0.5).clamp(170.0, 320.0);
    let mut names = col().w(names_w);
    for p in picks {
        let radio = el().size(15.0, 15.0).radius(7.5);
        let radio = if p.kept { radio.border(4.2, Color::WHITE).drop_shadow(0.0, 0.0, 10.0, Color::WHITE.alpha(0.4)) } else { radio.border(1.3, Color::srgb(0x7a7a7a)) };
        let (id, gone) = (p.id.clone(), p.id.clone());
        names = names.child(
            row()
                .key(format!("settings/merge/{}", p.id))
                .w_full()
                .h(PICK_H)
                .gap(11.0)
                .items_center()
                .child(
                    row()
                        .key(format!("settings/merge/{}/keep", p.id))
                        .grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .gap(11.0)
                        .items_center()
                        .cursor(Cursor::Pointer)
                        .role("radio")
                        .label(format!("show them all as {}", p.name))
                        .on_press(move |s: &mut State| choose(s, &id))
                        .child(radio)
                        .child(
                            text(p.name.clone())
                                .font(theme::ROW_NAME)
                                .color(if p.kept { theme::bright() } else { theme::soft() })
                                .truncate()
                                .min_w(0.0),
                        ),
                )
                .child(text(format::tokens(p.tokens)).font(theme::MONO_SM).color(theme::dim()))
                .child(cross(format!("settings/merge/{}/drop", p.id), "leave out".into()).on_press(move |s: &mut State| s.settings_tick(&gone))),
        );
    }
    let mut beams: Vec<Color> = picks.iter().map(|p| lit(p.color)).collect();
    if alone {
        names = names.child(
            row()
                .h(PICK_H)
                .gap(11.0)
                .items_center()
                .child(el().size(15.0, 15.0).radius(7.5).border(1.3, Color::WHITE.alpha(0.25)))
                .child(text(format!("tick another {kind}")).font(theme::CAPTION).color(theme::dim())),
        );
        beams.push(Color::WHITE.alpha(0.18));
    }
    let glow = picks.iter().find(|p| p.kept).map_or(Color::WHITE, |p| p.color);
    let label_h = 24.0;
    let shown = col()
        .grow(1.0)
        .min_w(0.0)
        .child(text("shown as").font(theme::LABEL).color(theme::dim()).h(label_h).pl(16.0))
        .child(into.w_full().h(44.0).px(16.0).radius(15.0).drop_shadow(0.0, 0.0, 30.0, glow.alpha(0.13)))
        // As much under the name as over it, so the beams meet its middle.
        .child(el().h(label_h));
    let n = picks.len();
    col()
        .key("settings/merge")
        .child(title(&if alone { "merge with…".to_string() } else { format!("merge {n} {kind}s") }))
        .child(sub(format!("{} tokens{}", format::tokens(total), if alone { "" } else { " together" })).mt(6.0))
        .child(
            roomy("settings/merge/picks", frame.pane).py(6.0).mt(12.0).child(
                row()
                    .w_full()
                    .items_center()
                    .child(names)
                    .child(theme::glow(glyphs::beams(&beams, PICK_H, 64.0), glow.alpha(0.67), 5.0).ml(6.0))
                    .child(shown),
            ),
        )
        .child(
            row()
                .mt(16.0)
                .gap(10.0)
                .child(commit("settings/merge/go", if alone { "merge".into() } else { format!("merge {n} {kind}s") }, ready && !alone, run))
                .child(button("settings/merge/cancel", None, "cancel").on_press(|s: &mut State| s.settings_escape())),
        )
}

// ── suggestions ─────────────────────────────────────────────────────────

/// A model suggestion: what, where it would go, and an answer each way.
struct Offered {
    key: String,
    what: String,
    about: String,
    /// Where to, in its colour, or a question in grey.
    to: String,
    color: Option<Color>,
    yes: &'static str,
    no: &'static str,
}

fn offered(o: Offered, pane: f32, yes: impl Fn(&mut State, &mut Tx) + 'static, no: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    const ANSWERS: f32 = 168.0;
    let to = text(o.to).font(theme::ROW_NAME).color(o.color.map_or(theme::dim(), lit)).truncate();
    let to = match o.color {
        Some(c) => to.text_shadow(0.0, 0.0, 14.0, c),
        None => to,
    };
    let what = text(o.what.clone()).key(format!("{}/what", o.key)).font(theme::MONO_SM).color(theme::text()).truncate_middle().help_when_truncated(o.what);
    let mut line = row().key(o.key.clone()).w_full().h(58.0).gap(14.0).items_center();
    if pane >= 480.0 {
        let to_w = (pane * 0.24).clamp(110.0, 170.0);
        // The answers always fit; the names share what is left.
        let what_w = (pane - ANSWERS - to_w - 24.0 - 3.0 * 14.0).min(270.0);
        let beam = match o.color {
            Some(c) => el().linear_gradient(PI / 2.0, [(0.0, c.alpha(0.0)), (1.0, c)]),
            None => el().linear_gradient(PI / 2.0, [(0.0, Color::TRANSPARENT), (0.4, Color::srgb(0x5a5a5a)), (1.0, Color::TRANSPARENT)]),
        };
        let mut run = row().grow(1.0).min_w(24.0).items_center().child(beam.grow(1.0).h(2.0).radius(2.0));
        if let Some(c) = o.color {
            run = run.child(el().size(6.0, 6.0).radius(3.0).ml(-5.0).fill(c).drop_shadow(0.0, 0.0, 9.0, c));
        }
        line = line
            .child(
                col()
                    .max_w(what_w)
                    .min_w(0.0)
                    .child(what)
                    .child(text(o.about).font(theme::LABEL).color(theme::axis()).truncate().mt(4.0)),
            )
            .child(run)
            .child(row().w(to_w).child(to));
    } else {
        // Too narrow for a beam: where to goes under what.
        line = line.child(col().grow(1.0).min_w(0.0).child(what).child(to.mt(3.0)));
    }
    line.child(
        row()
            .w(ANSWERS)
            .gap(6.0)
            .justify_end()
            .child(small(format!("{}/yes", o.key), o.yes, false).on_press(yes))
            .child(small(format!("{}/no", o.key), o.no, true).on_press(no)),
    )
}

/// One of the two folders a question is about.
struct Side {
    /// How it stands to the other: "was", "now", "gone".
    label: &'static str,
    path: String,
    tokens: i64,
}

/// A question about two folders: what happened in words, the two of them
/// running into the project they make, and what each answer does.
struct Question {
    key: String,
    says: String,
    because: String,
    sides: [Side; 2],
    name: String,
    color: Color,
    /// Each answer, with what comes of it.
    yes: (&'static str, String),
    no: (&'static str, String),
}

fn question(q: Question, pane: f32, yes: impl Fn(&mut State, &mut Tx) + 'static, no: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    const SIDE_H: f32 = 30.0;
    let name_w = (pane * 0.24).clamp(88.0, 190.0);
    let beam_w = if pane < 480.0 { 34.0 } else { 56.0 };
    let key = &q.key;
    let sides = q.sides.iter().enumerate().map(|(i, side)| {
        row()
            .w_full()
            .h(SIDE_H)
            .gap(12.0)
            .items_center()
            .child(text(side.label).font(theme::CAPTION).color(theme::axis()).w(32.0))
            .child(
                row().grow(1.0).min_w(0.0).child(
                    text(side.path.clone())
                        .key(format!("{key}/side/{i}"))
                        .font(theme::MONO_SM)
                        .color(theme::text())
                        .truncate_middle()
                        .min_w(0.0)
                        .help_when_truncated(side.path.clone()),
                ),
            )
            .child(text(format::tokens(side.tokens)).font(theme::MONO_SM).color(theme::dim()).nowrap())
    });
    let line = lit(q.color);
    col()
        .key(key.clone())
        .w_full()
        .pb(38.0)
        .child(text(q.says).key(format!("{key}/says")).font(theme::PANE_NAME).color(theme::bright()).truncate().w_full())
        .child(text(q.because).font(theme::CAPTION).color(theme::dim()).truncate().w_full().mt(5.0))
        .child(
            row()
                .w_full()
                .mt(8.0)
                .items_center()
                .child(col().grow(1.0).min_w(0.0).children(sides))
                .child(theme::glow(glyphs::beams(&[line, line], SIDE_H, beam_w), q.color.alpha(0.67), 5.0).ml(8.0))
                .child(
                    row().w(name_w).pl(8.0).child(
                        text(q.name).font(theme::PANE_NAME).color(line).text_shadow(0.0, 0.0, 14.0, q.color).truncate().min_w(0.0),
                    ),
                ),
        )
        .child(
            row()
                .mt(12.0)
                .gap(8.0)
                .child(small(format!("{key}/yes"), q.yes.0, false).help(q.yes.1).on_press(yes))
                .child(small(format!("{key}/no"), q.no.0, true).help(q.no.1).on_press(no)),
        )
}

fn offers_pane(heading: &str, about: Option<&str>, all: Option<El>, rows: Vec<El>, pane: f32) -> El {
    let mut top = row().w_full().items_center().justify_between().gap(20.0).child(title(heading).grow(1.0).min_w(0.0));
    if let Some(all) = all {
        top = top.child(all);
    }
    // The glows need room at the sides, the last answer room under it.
    let list = scroller("settings/offers/list").w(pane + 40.0).ml(-20.0).px(20.0).grow(1.0).mt(18.0).pb(44.0).children(rows);
    col().key("settings/offers/pane").child(top).children(about.map(|about| sub(about.to_string()).mt(6.0))).child(list)
}
