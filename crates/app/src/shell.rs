//! The frame every page sits in: the brand mark, the lowercase nav whose
//! active word lights up over a glowing bar, and the sync indicator.

use std::f32::consts::PI;

use rune::{Anim, Color, Cursor, Cx, El, TextStyle, Transition, Tx, col, el, row, text, text_input};

use crate::aurora::Palette;
use crate::format;
use crate::motion;
use crate::service::Status;
use crate::state::{Page, State};
use crate::theme::{self, GUTTER};

/// The header's height. Everything in it, the macOS traffic lights included,
/// is centred on the line halfway down.
const HEADER_H: f32 = 48.0;
/// The height of a header item's text, and the room under it down to the bar.
const HEADER_TEXT_H: f32 = 20.0;
const HEADER_TEXT_PB: f32 = (HEADER_H - HEADER_TEXT_H) / 2.0;
/// The close button's top-left: on the header's line, as far in as it is down.
pub const TRAFFIC_LIGHTS: (f32, f32) = {
    let inset = (HEADER_H - rune::Chrome::TRAFFIC_LIGHT) / 2.0;
    (inset, inset)
};
/// From the last traffic light to the brand.
const BRAND_GAP: f32 = 20.0;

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
    // The colours a page is led by move behind it, drawn by the window's last
    // pass. Settings is for editing, so its corner only glows.
    s.swirl.show(palette(s));
    if let Some(c) = crate::pages::settings::wash(s) {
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
    root
}

/// The colours behind the page on screen.
fn palette(s: &State) -> Option<Palette> {
    use crate::pages::{activity, compare, families, models, projects, trends, wackchatter, wackcode};
    match s.page {
        Page::Overview | Page::Settings => None,
        Page::Models => models::palette(s),
        Page::Families => families::palette(s),
        Page::Projects => projects::palette(s),
        Page::Trends => trends::palette(s),
        Page::Activity => activity::palette(s),
        Page::Compare => compare::palette(s),
        Page::WackCode => wackcode::palette(s),
        Page::WackChatter => wackchatter::palette(s),
    }
}

fn header(s: &State, cx: &mut Cx<State>) -> El {
    let brand = row()
        .key("brand")
        .items_center()
        .gap(10.0)
        .h(HEADER_TEXT_H)
        .mb(HEADER_TEXT_PB)
        .child(theme::halo(dot(6.0, theme::bright()), Color::WHITE.alpha(0.7), 10.0))
        .child(text("tokentrail").font(theme::BRAND).color(theme::bright()));

    // At the narrowest the words close up and the sync keeps only its dot, so
    // settings stays on screen.
    let narrow = cx.window_size().0 < NARROW;
    let pad = header_pad(narrow);
    // The brand starts past the traffic lights, or on the page's own edge
    // where there are none: full screen and Windows.
    let lights = cx.titlebar_inset();
    let lead = if lights > 0.0 { lights + BRAND_GAP } else { GUTTER };
    let nav = row().gap(if narrow { 2.0 } else { 10.0 }).children(Page::ALL.map(|page| {
        header_nav_word(
            format!("nav/{}", page.label()),
            page.label(),
            s.page == page,
            pad,
            move |s: &mut State, tx: &mut Tx| s.go(page, tx),
        )
    }));

    let mut header = row()
        .key("header")
        // The title bar: drags the window, and a double-click zooms it as
        // System Settings says. The nav words keep their own presses.
        .window_drag()
        .w_full()
        .h(HEADER_H)
        .pl(lead)
        .pr(GUTTER)
        .items_end()
        .justify_between()
        .child(row().items_end().gap(if narrow { 24.0 } else { 40.0 }).child(brand).child(nav))
        .child(
            row()
                .items_end()
                .mr(-pad)
                .gap(if narrow { 4.0 } else { 14.0 })
                .child(sync_indicator(s, narrow).h(HEADER_TEXT_H).mb(HEADER_TEXT_PB))
                .child(header_nav_word(
                    "nav/settings".into(),
                    Page::Settings.label(),
                    s.page == Page::Settings,
                    pad,
                    |s: &mut State, tx: &mut Tx| s.go(Page::Settings, tx),
                )),
        );
    if let Some(bar) = header_nav_bar(s, cx) {
        header = header.child(bar);
    }
    header
}

/// Below this width the header closes up.
const NARROW: f32 = 1200.0;

/// The padding either side of a header word.
fn header_pad(narrow: bool) -> f32 {
    if narrow { 5.0 } else { 8.0 }
}

/// The one lit bar under the active header word. It is positioned over the
/// active word's laid-out rect and animates its frame, so changing pages
/// slides the bar from the old word to the new one.
fn header_nav_bar(s: &State, cx: &Cx<State>) -> Option<El> {
    const BAR_H: f32 = 2.0;
    let header = cx.layout("header")?;
    let word = cx.layout(&format!("nav/{}", s.page.label()))?;
    let pad = header_pad(cx.window_size().0 < NARROW);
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
    let mark = theme::halo(dot(5.0, color), color, 8.0);
    if narrow {
        return row().key("sync").items_center().help(label).child(mark);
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

/// The window width from which a page's header stands on one line.
pub const ROOMY: f32 = 1180.0;

pub fn roomy(cx: &Cx<State>) -> bool {
    cx.window_size().0 >= ROOMY
}

const PAGE_HEAD_PT: f32 = 22.0;
const PAGE_CAPTION_GAP: f32 = 10.0;

/// How tall `page_head` stands.
pub fn page_head_h(roomy: bool) -> f32 {
    let caption = if roomy { 0.0 } else { PAGE_CAPTION_GAP + theme::CAPTION.size * 1.3 };
    PAGE_HEAD_PT + theme::TITLE.size + caption
}

/// A page's lowercase title.
pub fn page_title(name: &str) -> El {
    text(name.to_string()).font(theme::TITLE).color(theme::bright()).text_shadow(0.0, 0.0, 40.0, Color::WHITE.alpha(0.14))
}

/// The title of a page about one app: its dot and glow.
pub fn marked_title(name: &str, color: Color) -> El {
    row()
        .items_center()
        .gap(16.0)
        .child(theme::halo(dot(14.0, color), color, 18.0))
        .child(text(name.to_string()).font(theme::TITLE).color(theme::bright()).text_shadow(0.0, 0.0, 36.0, color.alpha(0.5)))
}

/// What a page covers, in a few words beside its title.
pub fn page_caption(says: String) -> El {
    text(says).font(theme::CAPTION).color(theme::soft())
}

/// The head of every page: its title, what it covers and its switches, all on
/// the title's baseline. A narrow window has no room for the caption beside
/// the title, so it goes under. `switches` are `NAV_SM` nav words; the last
/// group keeps the corner, so the range is in one place on every page.
pub fn page_head(page: &str, title: El, caption: El, switches: Option<El>, roomy: bool) -> El {
    let (name, foot) = if roomy {
        // The switches' bars hang below the line.
        (row().items_end().gap(20.0).child(title).child(caption.mb(4.0)), -6.0)
    } else {
        (col().child(title).child(caption.mt(PAGE_CAPTION_GAP)), 2.0)
    };
    let mut head = row()
        .key(format!("{page}/head"))
        .w_full()
        .px(GUTTER)
        .pt(PAGE_HEAD_PT)
        .items_end()
        .justify_between()
        .gap(36.0)
        .child(name.min_w(0.0));
    if let Some(switches) = switches {
        head = head.child(switches.mb(foot));
    }
    head
}

/// The void's search field: a soft capsule that brightens when focused, with
/// a steady caret (a blinking one would keep frames running).
pub fn search_field(
    edit: &rune::TextEdit,
    placeholder: &str,
    key: &str,
    lens: impl for<'a> Fn(&'a mut State) -> &'a mut rune::TextEdit + 'static,
) -> El {
    let focused = edit.focused;
    row()
        .key(format!("{key}/box"))
        .w(180.0)
        .h(30.0)
        .px(12.0)
        .radius(15.0)
        .items_center()
        .fill(Color::WHITE.alpha(if focused { 0.08 } else { 0.05 }))
        .border(1.0, Color::WHITE.alpha(if focused { 0.14 } else { 0.0 }))
        .child(
            text_input(edit, theme::CAPTION)
                .key(key.to_string())
                .label(placeholder.to_string())
                .color(theme::text())
                .placeholder(placeholder.to_string(), theme::axis())
                .single_line()
                .caret_blink(false)
                .w_full()
                .on_edit(lens),
        )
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
    pad: f32,
    pick: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    col()
        .key(key)
        .px(pad)
        // The strip above the words stays free to drag the window by.
        .pt(2.0)
        .pb(HEADER_TEXT_PB)
        .items_center()
        .cursor(Cursor::Pointer)
        .motion(motion::NAV_COLOR)
        .role("tab")
        .label(label.to_string())
        .on_press(pick)
        .child(row().h(HEADER_TEXT_H).items_center().child(nav_text(label, on, theme::NAV)))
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
