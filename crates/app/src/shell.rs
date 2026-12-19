//! The frame every page sits in: the brand mark, the lowercase nav whose
//! active word lights up over a glowing bar, and the sync indicator.

use std::f32::consts::PI;

use rune::{Anim, Color, Cursor, Cx, El, TextStyle, Transition, Tx, col, el, row, text};

use crate::format;
use crate::motion;
use crate::service::Status;
use crate::state::{Page, State};
use crate::theme::{self, GUTTER};

/// A figure that counts where it stands (`State::counted`): its settled
/// value, drawn invisibly, holds the width, and the count is drawn over it
/// from the same left edge, so nothing beside it moves while it runs.
pub fn figure(key: impl Into<String>, shown: String, settled: String, font: TextStyle, color: Color) -> El {
    col()
        .key(key.into())
        .child(text(settled).font(font).color(Color::TRANSPARENT))
        .child(text(shown).font(font).color(color).absolute(0.0, 0.0))
}

/// How a page's sections arrive: TT1's rise, 10 pt up out of nothing on its
/// ease-out (`motion::RISE`), each a moment after the one above. They leave
/// at once, so a page switch answers the click in its own frame.
pub fn rise(el: El, k: usize) -> El {
    let enter = Transition::offset(0.0, 10.0).combined(Transition::opacity());
    el.transition(Transition::asymmetric(enter, Transition::identity()))
        .transition_motion(motion::RISE, Anim::INSTANT)
        .enter_delay(k as f32 * motion::RISE_STAGGER)
}

pub fn view(s: &State, cx: &mut Cx<State>, body: El) -> El {
    let mut root = col().w_full().h_full().fill(theme::bg()).child(header(s, cx)).child(body);
    // A model, project or trends page glows faintly from the top-left corner in its
    // colour (the leader's, on a list), springing to a new one as it changes.
    // It lies over everything, screened: black takes the tint, white stays
    // white, and whatever scrolls or pins under it is tinted alike, so no
    // band ever shows an edge against it.
    if let Some(c) = crate::pages::models::wash(s)
        .or_else(|| crate::pages::families::wash(s))
        .or_else(|| crate::pages::projects::wash(s))
        .or_else(|| crate::pages::trends::wash(s))
        .or_else(|| crate::pages::activity::wash(s))
        .or_else(|| crate::pages::wackcode::wash(s))
        .or_else(|| crate::pages::settings::wash(s))
    {
        root = root.child(
            el().key("wash")
                .absolute(0.0, 0.0)
                .w_full()
                .h(640.0)
                .inert()
                .blend_mode(rune::BlendMode::Screen)
                .radial_gradient([0.08, 0.0], [900.0, 560.0], [(0.0, c.alpha(0.18)), (0.72, Color::TRANSPARENT)]),
        );
    }
    if let Some((left, right)) = crate::pages::compare::washes(s) {
        for (key, color, at) in [("wash/a", left, [0.04, 0.0]), ("wash/b", right, [0.96, 0.0])] {
            root = root.child(
                el().key(key)
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h(600.0)
                    .inert()
                    .blend_mode(rune::BlendMode::Screen)
                    .radial_gradient(at, [760.0, 520.0], [(0.0, color.alpha(0.12)), (0.72, Color::TRANSPARENT)]),
            );
        }
    }
    if let Some((left, right)) = crate::pages::wackchatter::washes(s) {
        for (key, color, at, size) in [
            ("wc-wash/a", left, [0.10, 0.0], [900.0, 560.0]),
            ("wc-wash/b", right, [0.85, 0.10], [640.0, 480.0]),
        ] {
            root = root.child(
                el().key(key)
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h(640.0)
                    .inert()
                    .blend_mode(rune::BlendMode::Screen)
                    .radial_gradient(at, size, [(0.0, color.alpha(0.10)), (0.72, Color::TRANSPARENT)]),
            );
        }
    }
    root
}

fn header(s: &State, cx: &mut Cx<State>) -> El {
    let brand = row()
        .items_center()
        .gap(10.0)
        .pt(6.0)
        .pb(16.0)
        .child(theme::glow(dot(6.0, theme::bright()), Color::WHITE.alpha(0.7), 10.0))
        .child(text("tokentrail").font(theme::BRAND).color(theme::bright()));

    // At the narrowest the words close up and the sync keeps only its dot, so
    // settings stays on screen.
    let narrow = cx.window_size().0 < 1160.0;
    let nav = row().gap(if narrow { 2.0 } else { 10.0 }).children(Page::ALL.map(|page| {
        header_nav_word(
            format!("nav/{}", page.label()),
            page.label(),
            s.page == page,
            theme::NAV,
            move |s: &mut State, tx: &mut Tx| s.go(page, tx),
        )
    }));

    let mut header = row()
        .key("header")
        // The title bar: drags the window, and a double-click zooms it as
        // System Settings says. The nav words keep their own presses.
        .window_drag()
        .w_full()
        .px(GUTTER)
        .pt(28.0)
        .items_end()
        .justify_between()
        .child(row().items_end().gap(if narrow { 24.0 } else { 40.0 }).child(brand).child(nav))
        .child(
            row()
                .items_end()
                .mr(-8.0)
                .gap(if narrow { 4.0 } else { 14.0 })
                .child(sync_indicator(s, narrow).pt(6.0).pb(16.0))
                .child(header_nav_word(
                    "nav/settings".into(),
                    Page::Settings.label(),
                    s.page == Page::Settings,
                    theme::NAV,
                    |s: &mut State, tx: &mut Tx| s.go(Page::Settings, tx),
                )),
        );
    if let Some(bar) = header_nav_bar(s, cx) {
        header = header.child(bar);
    }
    header
}

/// The one lit bar under the active header word. It is positioned over the
/// active word's laid-out rect and animates its frame, so changing pages
/// slides the bar from the old word to the new one.
fn header_nav_bar(s: &State, cx: &Cx<State>) -> Option<El> {
    const BAR_H: f32 = 2.0;
    let header = cx.layout("header")?;
    let word = cx.layout(&format!("nav/{}", s.page.label()))?;
    let (pad, _) = nav_pad(theme::NAV);
    let w = (word[2] - pad * 2.0).max(0.0);
    let x = word[0] - header[0] + pad;
    let y = word[1] - header[1] + word[3] - BAR_H;
    Some(
        el()
            .key("nav/bar")
            .absolute(x, y)
            .w(w)
            .h(BAR_H)
            .radius(2.0)
            .linear_gradient(
                PI / 2.0,
                [
                    (0.0, Color::TRANSPARENT),
                    (0.3, Color::WHITE),
                    (0.7, Color::WHITE),
                    (1.0, Color::TRANSPARENT),
                ],
            )
            .drop_shadow(0.0, 0.0, 14.0, Color::WHITE.alpha(0.55))
            .frame_motion(motion::NAV)
            .transition(Transition::none())
            .inert(),
    )
}

fn sync_indicator(s: &State, narrow: bool) -> El {
    let (label, color) = match &s.status {
        Status::Opening => ("opening".to_string(), theme::mute()),
        Status::Importing => ("bringing over your history".to_string(), theme::live()),
        Status::Upgrading => ("updating your history".to_string(), theme::live()),
        Status::Failed(_) => ("sync paused".to_string(), Color::srgb(0xff5c5c)),
        Status::Ready if s.synced_at == 0 => ("syncing".to_string(), theme::live()),
        Status::Ready => (format!("synced {}", format::clock(s.synced_at)), theme::live()),
    };
    let mark = theme::glow(dot(5.0, color), color, 8.0);
    if narrow {
        return row().key("sync").items_center().h(37.0).help(label).child(mark);
    }
    row()
        .key("sync")
        .items_center()
        .gap(8.0)
        .child(mark)
        .child(text(label).font(theme::CAPTION).color(theme::mute()))
}

pub fn dot(d: f32, color: Color) -> El {
    el().size(d, d).radius(d / 2.0).fill(color)
}

/// One switchable word: the void nav's item, also used for the range picker.
/// The active word is white with a soft halo and a glowing bar springs in
/// under it; the others sit grey.
pub fn nav_word(
    key: String,
    label: &str,
    on: bool,
    font: TextStyle,
    pick: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    nav_word_with(key, label, None, on, font, pick)
}

/// The padding around a nav word, and whether it is one of the small ones.
fn nav_pad(font: TextStyle) -> (f32, bool) {
    let small = font.size < 14.0;
    (if small { 4.0 } else { 8.0 }, small)
}

/// A nav word's text, lit when it is the active one.
fn nav_text(label: &str, on: bool, font: TextStyle) -> El {
    let word = text(label.to_string())
        .font(font)
        .color(if on { theme::bright() } else { theme::mute() });
    if on { word.text_shadow(0.0, 0.0, 14.0, Color::WHITE.alpha(0.6)) } else { word }
}

/// A top-level header word. It reserves the same room for a bar as the other
/// nav words, but the header draws one shared bar over the active word.
fn header_nav_word(
    key: String,
    label: &str,
    on: bool,
    font: TextStyle,
    pick: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let (pad, small) = nav_pad(font);
    col()
        .key(key)
        .px(pad)
        .pt(if small { 4.0 } else { 6.0 })
        .pb(if small { 10.0 } else { 16.0 })
        .items_center()
        .cursor(Cursor::Pointer)
        .motion(motion::NAV_COLOR)
        .role("tab")
        .label(label.to_string())
        .on_press(pick)
        .child(nav_text(label, on, font))
}

/// A nav word with something small after it (a count), over the same bar.
pub fn nav_word_with(
    key: String,
    label: &str,
    after: Option<El>,
    on: bool,
    font: TextStyle,
    pick: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let word = nav_text(label, on, font);
    let (pad, small) = nav_pad(font);
    // The bar overhangs the word a little; the padding that makes room for it
    // is there on every word, so lighting one up never moves its neighbours.
    let bar = el()
        .key(format!("{key}/bar"))
        .w_full()
        .h(2.0)
        .radius(2.0)
        .linear_gradient(
            PI / 2.0,
            [
                (0.0, Color::TRANSPARENT),
                (0.3, Color::WHITE),
                (0.7, Color::WHITE),
                (1.0, Color::TRANSPARENT),
            ],
        )
        .drop_shadow(0.0, 0.0, 14.0, Color::WHITE.alpha(0.55))
        .opacity(if on { 1.0 } else { 0.0 })
        .scale(if on { 1.0 } else { 0.2 })
        .opacity_motion(motion::NAV)
        .scale_motion(motion::NAV);
    col()
        .key(key)
        .px(pad)
        .pt(if small { 4.0 } else { 6.0 })
        .gap(if small { 8.0 } else { 14.0 })
        .items_center()
        .cursor(Cursor::Pointer)
        .motion(motion::NAV_COLOR)
        .role("tab")
        .label(label.to_string())
        .on_press(pick)
        .child(match after {
            Some(after) => row().items_center().gap(6.0).child(word).child(after),
            None => word,
        })
        .child(bar)
}
