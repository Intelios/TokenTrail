//! WackChatter: the current library's characters, message rhythm and writing
//! habits beside the WackChatter ledger's measured tokens.

use std::collections::hash_map::DefaultHasher;
use std::f32::consts::{FRAC_PI_2, PI};
use std::hash::{Hash, Hasher};

use rune::{
    canvas, col, el, row, text, Align, Anim, Color, Cursor, Cx, Edge, El, GridTrack, LineCap,
    Path, Shape, SurfaceFit, Transition,
};
use tt_core::pages::wackchatter::{
    BucketUnit, WackBucket, WackChatterLibrary, WackChatterRange, WackFeature, WackHabits, WackLibraryState, WackModelRow,
    WackWhen,
};
use tt_core::pages::{fold_quiet, Column};

use crate::format;
use crate::motion;
use crate::service::Command;
use crate::shell::{dot, figure, marked_title, nav_word, page_caption, page_head, rise, roomy};
use crate::state::{Page, State, WACKCHATTER_RANGES};
use crate::theme::{self, GUTTER};
use crate::aurora::Palette;
use crate::widgets::columns::{self, Geometry, Scale};
use crate::widgets::marks;

const CHART_H: f32 = 190.0;
const HOUR_H: f32 = 150.0;
const BUCKET_H: f32 = 132.0;
const TOP_CARD_W: f32 = 216.0;
/// Each feature's name and colour. The stack draws them in the core's
/// `FEATURE_ORDER`, so neighbours there are kept apart here.
const FEATURES: [(&str, &str, u32); 13] = [
    ("chat", "chat", 0x00c2c2),
    ("summary", "summaries", 0xc8e600),
    ("memory", "memory", 0xff1f6f),
    ("recap", "recaps", 0x3d8eff),
    ("arena", "arena", 0xff4d00),
    ("impersonate", "impersonation", 0x2e9e6b),
    ("cocreator", "co-creator", 0xc45fb0),
    ("cocreatorSideChat", "co-creator side chat", 0xf0a8e0),
    ("persona", "persona derivation", 0xe0a030),
    ("groupDirector", "group director", 0xe8e8e8),
    ("groupProfiles", "group profiles", 0x9fb4d8),
    ("presetCocreator", "preset co-creator", 0x7c5cff),
    ("presetTest", "preset tests", 0xff9478),
];

pub(super) fn lime() -> Color {
    theme::source_color("wackchatter")
}
fn blue() -> Color {
    Color::srgb(0x3d8eff)
}
fn green() -> Color {
    Color::srgb(0x7cf0b4)
}
fn amber() -> Color {
    Color::srgb(0xffb000)
}
fn red() -> Color {
    Color::srgb(0xff6b81)
}
fn violet() -> Color {
    Color::srgb(0x7c5cff)
}
fn rgb(hex: u32) -> Color {
    Color::srgb(hex & 0xffffff)
}

fn feature_label(name: &str) -> String {
    FEATURES.iter().find(|f| f.0 == name).map_or(name, |f| f.1).to_string()
}

fn feature_color(name: &str) -> Color {
    FEATURES.iter().find(|f| f.0 == name).map_or(Color::srgb(0x8a8578), |f| rgb(f.2))
}

pub(super) fn character_color(lib: Option<&WackChatterLibrary>, id: &str) -> Color {
    lib.and_then(|l| l.characters.iter().find(|c| c.id == id))
        .map(|c| rgb(c.color))
        .unwrap_or(Color::srgb(0x8a8a8a))
}

pub(super) fn character_name(lib: Option<&WackChatterLibrary>, id: &str) -> String {
    lib.and_then(|l| l.characters.iter().find(|c| c.id == id))
        .map(|c| c.name.clone())
        .unwrap_or_else(|| id.strip_suffix(".png").unwrap_or(id).to_string())
}

/// Whether a deep link asked for a different library than the one on screen.
pub(super) fn wrong_library(s: &State, lib: &WackChatterLibrary) -> bool {
    s.wackchatter
        .link
        .as_ref()
        .and_then(|l| l.library.as_deref())
        .is_some_and(|requested| lib.id != requested)
}

/// The character a deep link asked for, when it belongs to the library on
/// screen. A link for another library lights nothing here.
fn linked_character(s: &State) -> Option<&str> {
    let link = s.wackchatter.link.as_ref()?;
    let id = link.character.as_deref()?;
    let lib = s.wackchatter.library.as_deref()?;
    if wrong_library(s, lib) {
        return None;
    }
    lib.characters.iter().any(|c| c.id == id).then_some(id)
}

/// A short label for the name under a message bucket.
fn short_name(name: &str) -> String {
    for title in ["The ", "Dr. ", "Lady ", "Captain ", "Old ", "Madame "] {
        if let Some(rest) = name.strip_prefix(title) {
            return rest.split_whitespace().next().unwrap_or(rest).to_string();
        }
    }
    name.split_whitespace().next().unwrap_or(name).to_string()
}

fn weekday_plural(day: usize) -> &'static str {
    ["mondays", "tuesdays", "wednesdays", "thursdays", "fridays", "saturdays", "sundays"]
        [day.min(6)]
}
fn weekday_short(day: usize) -> &'static str {
    ["mon", "tue", "wed", "thu", "fri", "sat", "sun"][day.min(6)]
}

pub(super) fn since_text(ms: i64) -> String {
    match jiff::Timestamp::from_millisecond(ms) {
        Ok(t) => {
            let d = t.to_zoned(jiff::tz::TimeZone::system()).date().to_string();
            format::long_date(&d)
        }
        Err(_) => "—".into(),
    }
}


/// Figures that count when the page arrives or the range changes.
pub fn figures(lib: &WackChatterLibrary, r: &WackChatterRange) -> Vec<(String, f64)> {
    let reroll = if lib.habits.replies > 0 {
        lib.habits.rerolled_replies as f64 / lib.habits.replies as f64
    } else {
        0.0
    };
    let reason = if lib.habits.swipes > 0 {
        lib.habits.reasoning_swipes as f64 / lib.habits.swipes as f64
    } else {
        0.0
    };
    let mut out = vec![
        ("wackchatter/tokens".into(), r.tokens as f64),
        ("wackchatter/messages".into(), r.messages as f64),
        ("wackchatter/chats".into(), r.chats as f64),
        ("wackchatter/swipes".into(), r.swipes as f64),
        ("wackchatter/cost".into(), r.cost_usd.unwrap_or(0.0)),
        ("wackchatter/current".into(), r.when.current_streak as f64),
        ("wackchatter/longest".into(), r.when.longest_streak as f64),
        ("wackchatter/active".into(), r.when.active_days as f64),
        ("wackchatter/reroll".into(), reroll * 100.0),
        ("wackchatter/reason".into(), reason * 100.0),
        ("wackchatter/branched".into(), lib.habits.branched_chats as f64),
        ("wackchatter/deleted".into(), lib.habits.deleted_chats as f64),
        ("wackchatter/cocreator".into(), lib.habits.co_creator_sessions as f64),
        ("wackchatter/longest_chat".into(), lib.habits.longest_chat_messages as f64),
    ];
    for f in &r.features {
        out.push((format!("wackchatter/feature/{}", f.name), f.tokens as f64));
    }
    out
}

/// The colours behind the page: WackChatter lime and the range's top aura, or
/// the linked character's aura. An open card has its character's alone.
pub fn palette(s: &State) -> Option<Palette> {
    (s.page == Page::WackChatter).then_some(())?;
    if let Some(card) = &s.wackchatter.card {
        return Palette::ranked([theme::lift(character_color(s.wackchatter.library.as_deref(), &card.character))]);
    }
    Palette::ranked({
        let top = linked_character(s)
            .or_else(|| {
                s.wackchatter
                    .range_snap
                    .as_ref()
                    .and_then(|r| r.cast.first())
                    .map(|c| c.character_id.as_str())
            })
            .map(|id| character_color(s.wackchatter.library.as_deref(), id))
            .unwrap_or_else(lime);
        [lime(), top]
    })
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let Some(lib) = s.wackchatter.library.as_deref() else {
        if let Some(e) = &s.wackchatter.error {
            return col()
                .key("wackchatter")
                .w_full()
                .px(GUTTER)
                .pt(40.0)
                .child(text(format!("couldn't read WackChatter: {e}")).font(theme::BODY).color(theme::dim()));
        }
        return crate::pages::overview::waiting(s);
    };
    if lib.state != WackLibraryState::Ready {
        let message = match lib.state {
            WackLibraryState::Missing => "No WackChatter library found. Start WackChatter to see its statistics here.",
            WackLibraryState::Unavailable => {
                "This WackChatter library is unavailable. Reconnect its drive or start WackChatter with this library."
            }
            WackLibraryState::Ready => "",
        };
        return col()
            .key("wackchatter")
            .w_full()
            .child(rise(head(s, lib, roomy(cx)), 0))
            .child(text(message).font(theme::CAPTION).color(theme::dim()).px(GUTTER).pt(48.0));
    }
    if wrong_library(s, lib) {
        return col()
            .key("wackchatter")
            .w_full()
            .child(rise(head(s, lib, roomy(cx)), 0))
            .child(
                text("This WackChatter library is unavailable. Start WackChatter with this library, then try the link again.")
                    .font(theme::CAPTION)
                    .color(theme::dim())
                    .px(GUTTER)
                    .pt(48.0),
            );
    }
    let Some(page) = s.wackchatter.range_snap.as_deref() else {
        if let Some(e) = &s.wackchatter.error {
            return col()
                .key("wackchatter")
                .w_full()
                .px(GUTTER)
                .pt(40.0)
                .child(text(format!("couldn't read WackChatter: {e}")).font(theme::BODY).color(theme::dim()));
        }
        return crate::pages::overview::waiting(s);
    };
    let mut body = col().key("wackchatter").w_full().child(rise(head(s, lib, roomy(cx)), 0));
    if let Some(e) = &s.wackchatter.error {
        body = body.child(
            row()
                .w_full()
                .px(GUTTER)
                .pt(8.0)
                .child(text(format!("couldn't refresh WackChatter: {e}")).font(theme::LABEL).color(theme::dim())),
        );
    }
    if !page.has_messages && !page.has_usage {
        return body.child(text("no conversations or recorded usage yet").font(theme::CAPTION).color(theme::dim()).px(GUTTER).pt(46.0));
    }
    body.child(rise(stats(s, lib, page), 1))
        .child(rise(cast_section(s, lib, page), 2))
        .child(rise(bucket_section(s, lib, page), 3))
        .child(rise(feature_section(s, lib, page), 4))
        .child(rise(writing_section(s, lib, page), 5))
        .child(rise(play_section(s, lib, page), 6))
}

fn head(s: &State, lib: &WackChatterLibrary, roomy: bool) -> El {
    let w = &s.wackchatter;
    let since = lib.since.map(|ms| format!(" · since {}", since_text(ms))).unwrap_or_default();
    let sub = format!("{} characters{} · {}", lib.characters.len(), since, lib.name);
    let ready = lib.state == WackLibraryState::Ready;
    let mut caption = row().items_center().gap(20.0).min_w(0.0).child(page_caption(sub).truncate());
    if ready {
        caption = caption.child(open_link(lib, None));
    }
    let ranges = (ready && !wrong_library(s, lib)).then(|| {
        row().gap(10.0).children(WACKCHATTER_RANGES.map(|r| {
            nav_word(
                format!("wackchatter/range/{}", r.label()),
                r.label(),
                w.range == r,
                theme::NAV_SM,
                move |s: &mut State, _: &mut rune::Tx| s.set_wackchatter_range(r),
            )
        }))
    });
    let mut out = col().w_full().child(page_head("wackchatter", marked_title("wackchatter", lime()), caption, ranges, roomy));
    if let Some(notice) = notice(s) {
        out = out.child(notice.px(GUTTER).pt(12.0));
    }
    out
}

/// Opens WackChatter itself, on `character` if there is one.
pub(super) fn open_link(lib: &WackChatterLibrary, character: Option<&str>) -> El {
    let (library, character) = (lib.id.clone(), character.map(str::to_string));
    text(if character.is_some() { "open in wackchatter ↗" } else { "open wackchatter ↗" })
        .key("wackchatter/open")
        .font(theme::CAPTION)
        .color(theme::soft())
        .hover_brightness(1.4)
        .cursor(Cursor::Pointer)
        .role("button")
        .on_press(move |s: &mut State, _: &mut rune::Tx| {
            let command = Command::OpenWackChatter { library: library.clone(), character: character.clone() };
            s.wackchatter.open_seq = s.shared.send(command);
            s.wackchatter.notice = None;
        })
}

/// Why WackChatter didn't open, after asking it to.
pub(super) fn notice(s: &State) -> Option<El> {
    Some(text(s.wackchatter.notice.clone()?).font(theme::LABEL).color(amber()))
}

fn stat(_s: &State, key: &str, settled: String, shown: String, color: Color, caption: String) -> El {
    col()
        .key(format!("wackchatter/stat/{key}"))
        .child(figure(format!("wackchatter/stat/{key}/value"), shown, settled, theme::CARD_STAT, color))
        .child(text(caption).font(theme::LABEL).color(theme::dim()).mt(8.0))
}

fn sparkline(page: &WackChatterRange) -> Option<El> {
    let start = page.days.len().saturating_sub(40);
    let slice = &page.days[start..];
    if slice.len() < 2 || slice.iter().all(|d| d.tokens == 0) {
        return None;
    }
    let mut h = DefaultHasher::new();
    slice.len().hash(&mut h);
    for d in slice {
        d.tokens.hash(&mut h);
    }
    Some(rune::memo("wackchatter/sparkline", h.finish(), || {
        let max = slice.iter().map(|d| d.tokens).max().unwrap_or(1).max(1) as f32;
        let n = slice.len();
        let pts: Vec<[f32; 2]> = slice
            .iter()
            .enumerate()
            .map(|(i, d)| [i as f32 / (n - 1) as f32 * 200.0, 42.0 - d.tokens as f32 / max * 38.0])
            .collect();
        let path = columns::smooth(&pts, 42.0);
        let line = canvas(Shape::new().stroke_path(&path, 1.6, LineCap::Round, lime())).w(200.0).h(44.0);
        theme::glow(line, lime(), 6.0).ml(18.0).mb(26.0)
    }))
}

fn stats(s: &State, lib: &WackChatterLibrary, page: &WackChatterRange) -> El {
    let tokens_n = s.counted("wackchatter/tokens", page.tokens as f64).round() as i64;
    let tokens = format::tokens(tokens_n);
    let tokens_settled = format::tokens(page.tokens);
    let est = if page.estimated_tokens > 0 {
        format!(" · +{} estimated", format::tokens(page.estimated_tokens))
    } else {
        String::new()
    };
    let messages = format::grouped(s.counted("wackchatter/messages", page.messages as f64).round() as i64);
    let messages_settled = format::grouped(page.messages);
    let chats = format::grouped(s.counted("wackchatter/chats", page.chats as f64).round() as i64);
    let chats_settled = format::grouped(page.chats);
    let swipes = format::grouped(s.counted("wackchatter/swipes", page.swipes as f64).round() as i64);
    let swipes_settled = format::grouped(page.swipes);
    let cost_shown = page
        .cost_usd
        .map(|_| format::cost(Some(s.counted("wackchatter/cost", page.cost_usd.unwrap_or(0.0)))))
        .unwrap_or_else(|| "—".into());
    let cost_settled = format::cost(page.cost_usd);
    let per_m = page
        .cost_usd
        .filter(|_| page.tokens > 0)
        .map(|c| format!(" · ${:.2} per million", c / page.tokens as f64 * 1_000_000.0))
        .unwrap_or_default();
    let mut hero = row().key("wackchatter/hero").items_end().child(
        col().child(
            row()
                .items_end()
                .child(figure("wackchatter/hero/tokens", tokens, tokens_settled, theme::CARD_HERO, theme::bright())),
        ),
    );
    if let Some(side) = sparkline(page) {
        hero = hero.child(side);
    }
    let mut strip = row()
        .key("wackchatter/stats")
        .w_full()
        .px(GUTTER)
        .pt(40.0)
        .items_end()
        .justify_between()
        .gap(16.0)
        .flex_wrap()
        .child(
            col()
                .child(hero)
                .child(
                    text(format!(
                        "tokens · {} generations{}",
                        format::grouped(page.generations),
                        est
                    ))
                    .font(theme::LABEL)
                    .color(theme::dim())
                    .mt(8.0),
                ),
        );
    strip = strip
        .child(stat(
            s,
            "messages",
            messages_settled,
            messages,
            theme::bright(),
            format!("messages · {} from you", format::grouped(page.user_messages)),
        ))
        .child(stat(
            s,
            "chats",
            chats_settled,
            chats,
            theme::bright(),
            format!("chats · {} group{}", format::grouped(page.groups), if page.groups == 1 { "" } else { "s" }),
        ))
        .child(stat(
            s,
            "swipes",
            swipes_settled,
            swipes,
            theme::bright(),
            format!("swipes · {} replies", format::grouped(page.replies)),
        ))
        .child(stat(
            s,
            "cost",
            cost_settled,
            cost_shown,
            theme::bright(),
            format!("est. cost{per_m}"),
        ));
    let _ = lib;
    strip
}

// ---------------------------------------------------------------------------
// Who you spend time with


fn spark_path(values: &[i64], aura: Color) -> El {
    let max = values.iter().copied().max().unwrap_or(1).max(1) as f32;
    let n = values.len().max(2);
    let pts: Vec<[f32; 2]> = values
        .iter()
        .enumerate()
        .map(|(i, v)| [i as f32 / (n - 1) as f32 * 188.0, 22.0 - *v as f32 / max * 20.0])
        .collect();
    let path = columns::smooth(&pts, 22.0);
    theme::glow(
        canvas(Shape::new().stroke_path(&path, 1.6, LineCap::Round, aura)).w(188.0).h(24.0),
        aura.alpha(0.7),
        4.0,
    )
}

pub(super) fn portrait<'a>(s: &'a State, lib: &WackChatterLibrary, id: &str) -> Option<&'a rune::Pixels> {
    let ch = lib.characters.iter().find(|c| c.id == id)?;
    s.wackchatter
        .portraits
        .get(&(lib.id.clone(), ch.id.clone(), ch.portrait_version))
}

fn shade() -> El {
    el()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .radius(14.0)
        .linear_gradient(PI, [
            (0.38, Color::TRANSPARENT),
            (0.72, Color::BLACK.alpha(0.55)),
            (1.0, Color::BLACK.alpha(0.92)),
        ])
}

/// A portrait that opens its character's card.
fn opens(card: El, id: &str, name: &str) -> El {
    let id = id.to_string();
    card.cursor(Cursor::Pointer)
        .role("button")
        .label(format!("open {name}'s card"))
        .hover_brightness(1.14)
        .on_press(move |s: &mut State| s.open_character(id.clone()))
}

fn top_card(s: &State, lib: &WackChatterLibrary, page: &WackChatterRange, c: &tt_core::pages::wackchatter::WackCastActivity) -> El {
    let aura = character_color(Some(lib), &c.character_id);
    let name = character_name(Some(lib), &c.character_id);
    let linked = linked_character(s) == Some(c.character_id.as_str());
    let first = lib
        .characters
        .iter()
        .find(|x| x.id == c.character_id)
        .and_then(|x| x.first_chat)
        .map(since_text)
        .unwrap_or_else(|| "—".into());
    let mut card = opens(col(), &c.character_id, &name)
        .key(format!("wackchatter/top-card/{}", c.character_id))
        .w(TOP_CARD_W)
        .h(TOP_CARD_W * 1.5)
        .radius(14.0)
        .px(14.0)
        .py(14.0)
        .justify_end()
        .drop_shadow(0.0, 0.0, 60.0, aura.alpha(if linked { 0.5 } else { 0.25 }));
    if linked {
        card = card.border(1.5, aura);
    }
    if let Some(px) = portrait(s, lib, &c.character_id) {
        card = card.pixels_fit(px, SurfaceFit::Fill);
    } else {
        card = card
            .linear_gradient(PI, [
                (0.0, aura.alpha(0.48)),
                (0.45, aura.alpha(0.14)),
                (1.0, Color::srgb(0x07)),
            ]);
    }
    card = card.child(shade());
    card = card.child(text("#1").font(theme::MONO_XS).color(theme::bright()).absolute(13.0, 11.0));
    let _ = page;
    card.child(
        col()
            .w_full()
            .child(text(name).font(theme::NAME_STAT).color(theme::bright()).truncate())
            .child(
                text(format!("{} replies · {} chats", format::grouped(c.replies), format::grouped(c.chats)))
                    .font(theme::MONO_XS)
                    .color(theme::soft())
                    .mt(8.0),
            )
            .child(text(format!("together since {first}")).font(theme::LABEL).color(theme::dim()).mt(6.0))
            .child(spark_path(&c.spark, aura).mt(8.0)),
    )
}

fn grid_card(s: &State, lib: &WackChatterLibrary, c: &tt_core::pages::wackchatter::WackCastActivity, rank: usize) -> El {
    let aura = character_color(Some(lib), &c.character_id);
    let name = character_name(Some(lib), &c.character_id);
    let linked = linked_character(s) == Some(c.character_id.as_str());
    let mut card = opens(col(), &c.character_id, &name)
        .key(format!("wackchatter/card/{}", c.character_id))
        .w_full()
        .aspect_ratio(2.0 / 3.0)
        .radius(14.0)
        .px(10.0)
        .py(10.0)
        .justify_between()
        .drop_shadow(0.0, 0.0, 34.0, aura.alpha(if linked { 0.42 } else { 0.18 }));
    if linked {
        card = card.border(1.5, aura);
    }
    if let Some(px) = portrait(s, lib, &c.character_id) {
        card = card.pixels_fit(px, SurfaceFit::Fill);
    } else {
        card = card
            .linear_gradient(PI, [
                (0.0, aura.alpha(0.4)),
                (0.45, aura.alpha(0.1)),
                (1.0, Color::srgb(0x07)),
            ]);
    }
    card = card.child(shade());
    card.child(text(format!("#{}", rank + 1)).font(theme::MONO_XS).color(theme::bright().alpha(0.75)))
        .child(
            col()
                .w_full()
                .child(text(name).font(theme::LABEL).color(theme::bright()).truncate())
                .child(text(format::grouped(c.replies)).font(theme::MONO_XS).color(theme::soft()).mt(5.0)),
        )
}

fn cast_section(s: &State, lib: &WackChatterLibrary, page: &WackChatterRange) -> El {
    let mut section = col().key("wackchatter/cast").w_full().px(GUTTER).pt(46.0);
    let count = page.cast.len();
    let mut head_row = row()
        .w_full()
        .justify_between()
        .items_end()
        .gap(16.0)
        .child(
            row().items_center().gap(8.0).child(
                text("who you spend time with").font(theme::CAPTION).color(theme::dim()),
            ).child(text(format!("{count} characters")).font(theme::LABEL).color(theme::mute())),
        );
    if count > 17 {
        let expanded = s.wackchatter.all_cast;
        head_row = head_row.child(
            text(if expanded { "show the top 17".into() } else { format!("show all {count}") })
                .key("wackchatter/show-all")
                .font(theme::LABEL)
                .color(theme::soft())
                .cursor(Cursor::Pointer)
                .role("button")
                .on_press(|s: &mut State, _: &mut rune::Tx| s.wackchatter.all_cast = !s.wackchatter.all_cast),
        );
    }
    section = section.child(head_row);
    let Some(top) = page.cast.first() else {
        return section.child(
            text("no conversations in this range")
                .font(theme::LABEL)
                .color(theme::dim())
                .mt(20.0),
        );
    };
    let limit = if s.wackchatter.all_cast { count } else { 17.min(count) };
    let grid: Vec<El> = page.cast.iter().skip(1).take(limit.saturating_sub(1)).enumerate()
        .map(|(i, c)| grid_card(s, lib, c, i + 1))
        .collect();
    let mut body = row().w_full().items_start().gap(16.0).mt(20.0).child(top_card(s, lib, page, top));
    if !grid.is_empty() {
        let tracks: Vec<GridTrack> = (0..8).map(|_| GridTrack::fr(1.0)).collect();
        let mut rows: Vec<El> = Vec::new();
        for chunk in grid.chunks(8) {
            let mut r = row().w_full().grid_columns(&tracks).gap(16.0).children(chunk.to_vec());
            if !rows.is_empty() {
                r = r.mt(16.0);
            }
            rows.push(r);
        }
        body = body.child(col().grow(1.0).min_w(0.0).children(rows));
    }
    section.child(body)
}

// ---------------------------------------------------------------------------
// Month/week/day bars

fn bucket_title(page: &WackChatterRange, b: &WackBucket) -> String {
    match page.buckets.unit {
        BucketUnit::Day => format::weekday_date(&b.start),
        BucketUnit::Week => format!("week of {}", format::long_date(&b.start)),
        BucketUnit::Month => format::month_year(&b.start),
    }
}

fn bucket_label(page: &WackChatterRange, b: &WackBucket) -> String {
    match page.buckets.unit {
        BucketUnit::Day => {
            let d = b.start.parse::<jiff::civil::Date>().ok().map(|d| d.weekday().to_monday_zero_offset() as usize).unwrap_or(0);
            weekday_short(d).to_string()
        }
        BucketUnit::Week => format::short_date(&b.start),
        BucketUnit::Month => {
            if &b.start[5..7] == "01" {
                format!("{} {}", format::month(&b.start), &b.start[2..4])
            } else {
                format::month(&b.start).to_string()
            }
        }
    }
}

fn set_bucket(s: &mut State, b: Option<usize>) {
    if s.wackchatter.hover_bucket != b {
        s.wackchatter.hover_bucket = b;
    }
}

fn bucket_section(s: &State, lib: &WackChatterLibrary, page: &WackChatterRange) -> El {
    let unit = match page.buckets.unit {
        BucketUnit::Day => "day by day",
        BucketUnit::Week => "week by week",
        BucketUnit::Month => "month by month",
    };
    let mut section = col().key("wackchatter/buckets").w_full().px(GUTTER).pt(46.0);
    let best_text = page.buckets.best.and_then(|i| page.buckets.items.get(i)).map(|b| {
        format!(
            "busiest {} · {} · {}",
            match page.buckets.unit {
                BucketUnit::Day => "day",
                BucketUnit::Week => "week",
                BucketUnit::Month => "month",
            },
            bucket_title(page, b),
            format::grouped(b.messages)
        )
    });
    let mut head_row = row()
        .w_full()
        .items_end()
        .justify_between()
        .gap(16.0)
        .flex_wrap()
        .child(
            row().items_center().gap(8.0)
                .child(text(unit).font(theme::CAPTION).color(theme::dim()))
                .child(text("messages, and who you talked to most").font(theme::LABEL).color(theme::mute())),
        );
    if let Some(best) = best_text {
        head_row = head_row.child(text(best).font(theme::LABEL).color(theme::soft()));
    }
    section = section.child(head_row);
    if page.buckets.items.is_empty() {
        return section.child(text("no messages in this range").font(theme::LABEL).color(theme::dim()).mt(20.0));
    }
    let buckets = &page.buckets.items;
    let n = buckets.len();
    let max = buckets
        .iter()
        .map(|b| b.messages.max(b.pace.unwrap_or(0)))
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    let gap = if n > 12 { 10.0 } else { 16.0 };
    let hover = s.wackchatter.hover_bucket.filter(|&i| i < n);
    let mut plot = row()
        .key("wackchatter/buckets/plot")
        .w_full()
        .h(BUCKET_H + 30.0)
        .gap(gap)
        .items_end()
        .mt(16.0)
        .on_hover_change(|s: &mut State, inside, _tx| {
            if !inside {
                set_bucket(s, None);
            }
        });
    for (i, b) in buckets.iter().enumerate() {
        let top_id = b.top.first().map(|(id, _)| id.as_str());
        let aura = top_id.map(|id| character_color(Some(lib), id)).unwrap_or(Color::srgb(0x8a8a8a));
        let best = page.buckets.best == Some(i);
        let color = if best { aura.mix(Color::WHITE, 0.35) } else { aura };
        let h = (b.messages as f32 / max * (BUCKET_H - 20.0)).max(if b.messages > 0 { 4.0 } else { 1.0 });
        let box_h = (b.messages.max(b.pace.unwrap_or(0)) as f32 / max * (BUCKET_H - 20.0)).max(3.0);
        let mut box_el = col()
            .w_full()
            .max_w(60.0)
            .h(box_h)
            .justify_end()
            .items_center()
            .radius(9.0);
        if let Some(pace) = b.pace.filter(|p| *p > b.messages) {
            let _ = pace;
            box_el = box_el.child(
                el()
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h(box_h)
                    .radius(9.0)
                    .linear_gradient(PI, [
                        (0.0, Color::WHITE.alpha(0.13)),
                        (0.7, Color::WHITE.alpha(0.03)),
                        (1.0, Color::TRANSPARENT),
                    ]),
            );
        }
        box_el = box_el.child(
            el()
                .w_full()
                .h(h)
                .radius(9.0)
                .linear_gradient(PI, [
                    (0.0, color),
                    (0.5, aura.alpha(0.53)),
                    (1.0, aura.alpha(0.08)),
                ])
                .opacity_motion(motion::GLIDE)
                .opacity(if hover.is_some_and(|x| x != i) { 0.35 } else { 1.0 }),
        );
        let total = if b.messages > 0 { format::grouped(b.messages) } else { String::new() };
        let label = bucket_label(page, b);
        let who = b
            .top
            .first()
            .map(|(id, _)| short_name(&character_name(Some(lib), id)))
            .unwrap_or_else(|| "—".into());
        let col_el = col()
            .key(format!("wackchatter/bucket/{}", b.start))
            .grow(1.0)
            .min_w(0.0)
            .items_center()
            .justify_end()
            .cursor(Cursor::Crosshair)
            .on_hover_change(move |s: &mut State, inside, _tx| {
                if inside {
                    set_bucket(s, Some(i));
                } else if s.wackchatter.hover_bucket == Some(i) {
                    set_bucket(s, None);
                }
            })
            .child(
                text(total)
                    .font(theme::MONO_XS)
                    .color(if best { theme::bright() } else { theme::soft() })
                    .mb(6.0),
            )
            .child(box_el)
            .child(text(label).font(theme::LABEL).color(if b.current { theme::bright() } else { theme::soft() }).mt(8.0))
            .child(
                row().items_center().gap(5.0).mt(4.0)
                    .child(dot(6.0, aura))
                    .child(text(who).font(theme::MONO_XS).color(theme::soft()).truncate()),
            );
        plot = plot.child(col_el);
    }
    if let Some(k) = hover {
        let b = &buckets[k];
        let x = (k as f32 + 0.5) / n as f32;
        let mut tip = columns::tip("wackchatter/buckets", 230.0);
        tip = tip
            .child(
                text(bucket_title(page, b))
                    .font(theme::LABEL)
                    .color(theme::dim()),
            )
            .child(
                text(format!("{} messages", format::grouped(b.messages)))
                    .font(theme::TIP_NUM)
                    .color(theme::bright())
                    .mt(6.0)
                    .mb(10.0),
            );
        for (id, count) in &b.top {
            let aura = character_color(Some(lib), id);
            tip = tip.child(
                row()
                    .items_center()
                    .gap(8.0)
                    .child(dot(6.0, aura))
                    .child(text(character_name(Some(lib), id)).font(theme::LABEL).color(aura).grow(1.0))
                    .child(text(format::grouped(*count)).font(theme::MONO_SM).color(theme::text())),
            );
        }
        if b.partial
            && b.current
            && let Some(pace) = b.pace
        {
            tip = tip.child(
                text(format!("so far · on pace for {}", format::grouped(pace)))
                    .font(theme::LABEL)
                    .color(theme::dim())
                    .mt(8.0),
            );
        }
        let tip = tip.absolute_frac(x, 0.0).mt(10.0).ml(if x > 0.6 { -246.0 } else { 16.0 });
        plot = plot.child(tip);
    }
    section.child(plot)
}

// ---------------------------------------------------------------------------
// The work behind your stories

fn feature_columns(page: &WackChatterRange) -> Vec<Column> {
    fold_quiet(&page.days.iter().map(|d| d.tokens > 0).collect::<Vec<_>>())
}

fn set_day(s: &mut State, k: Option<usize>) {
    if s.wackchatter.hover_day != k {
        s.wackchatter.hover_day = k;
    }
}

fn feature_bars(page: &WackChatterRange, geo: &Geometry, scale_top: f64, focus: Option<&str>) -> Vec<El> {
    let mut base_hash = DefaultHasher::new();
    (scale_top.to_bits(), geo.cols.len(), page.features.len()).hash(&mut base_hash);
    for (k, column) in geo.cols.iter().enumerate() {
        if let Column::Day(i) = *column {
            let day = &page.days[i];
            (k, &day.date, geo.x[k].to_bits(), geo.w[k].to_bits()).hash(&mut base_hash);
            day.by_feature.hash(&mut base_hash);
        }
    }
    let base_ver = base_hash.finish();

    let mut layers = Vec::new();
    let spread = (geo.cols.len() as f32 * 0.008).min(motion::GROW_SPREAD);
    for (pi, f) in page.features.iter().enumerate() {
        let any = geo.cols.iter().any(|c| matches!(*c, Column::Day(i) if page.days[i].by_feature.get(pi).copied().unwrap_or(0) > 0));
        if !any {
            continue;
        }
        let color = feature_color(&f.name);
        let mut lh = DefaultHasher::new();
        (base_ver, pi, &f.name).hash(&mut lh);
        let slots_el = rune::memo(format!("wackchatter/layer/{}/slots", f.name), lh.finish(), || {
            let dense = geo.cols.len() > 48;
            let mut slots = Vec::new();
            for (k, column) in geo.cols.iter().enumerate() {
                let Column::Day(i) = *column else { continue };
                let day = &page.days[i];
                let tokens = day.by_feature.get(pi).copied().unwrap_or(0);
                if tokens <= 0 {
                    continue;
                }
                let lower: i64 = day.by_feature.iter().take(pi).sum();
                let above = day.by_feature.iter().skip(pi + 1).any(|&v| v > 0);
                let scale_top = scale_top.max(1.0) as f32;
                let raw_h = tokens as f32 / scale_top * CHART_H;
                let h = raw_h.max(0.8);
                let lower_h = lower as f32 / scale_top * CHART_H;
                let cum_h = ((lower + tokens) as f32 / scale_top * CHART_H).max(1.0);
                let r = if above { 0.0 } else { 2.5 };
                let delay = spread * k as f32 / geo.cols.len().max(1) as f32;
                if dense {
                    // Direct 1-node bar placement avoids 2 extra layout wrappers per
                    // (feature, day) cell (~6,400 fewer layout nodes on long ranges).
                    let vis_h = if above { h } else { (cum_h - lower_h).clamp(0.0, h) };
                    let top = (CHART_H - lower_h - vis_h).max(0.0);
                    slots.push(
                        el().key(format!("wackchatter/bar/{}/{}", f.name, day.date))
                            .absolute_frac(geo.x[k] + geo.w[k] * 0.14, 0.0)
                            .mt(top)
                            .w_frac(geo.w[k] * 0.72)
                            .min_w(1.0)
                            .h(vis_h)
                            .fill(color)
                            .corners([r, r, 0.0, 0.0])
                            .clip_corners([r, r, 0.0, 0.0])
                            .transition(Transition::move_edge(Edge::Bottom))
                            .transition_motion(motion::GROW, Anim::INSTANT)
                            .enter_delay(delay),
                    );
                } else {
                    let seg = el()
                        .w_full()
                        .h(h)
                        .mb(lower_h)
                        .fill(color)
                        .corners([r, r, 0.0, 0.0])
                        .clip_corners([r, r, 0.0, 0.0]);
                    let grow = col()
                        .key(format!("wackchatter/bar/{}/{}", f.name, day.date))
                        .w_frac(0.72)
                        .max_w(40.0)
                        .min_w(1.0)
                        .h(cum_h)
                        .justify_end()
                        .items_center()
                        .clip_y()
                        .transition(Transition::move_edge(Edge::Bottom))
                        .transition_motion(motion::GROW, Anim::INSTANT)
                        .enter_delay(delay)
                        .child(seg);
                    slots.push(
                        col()
                            .key(format!("wackchatter/slot/{}/{}", f.name, day.date))
                            .absolute_frac(geo.x[k], 0.0)
                            .w_frac(geo.w[k])
                            .h(CHART_H)
                            .justify_end()
                            .items_center()
                            .child(grow),
                    );
                }
            }
            el().absolute(0.0, 0.0).w_full().h(CHART_H).clip_y().children(slots)
        });
        let dim = focus.is_some_and(|x| x != f.name);
        let layer = el()
            .key(format!("wackchatter/layer/{}", f.name))
            .absolute(0.0, 0.0)
            .w_full()
            .h(CHART_H)
            .child(slots_el);
        layers.push(
            theme::glow(layer, color.alpha(if dim { 0.12 } else { 0.45 }), 7.0)
                .opacity(if dim { 0.14 } else { 1.0 })
                .opacity_motion(motion::GLIDE),
        );
    }
    layers
}


fn feature_tip(page: &WackChatterRange, geo: &Geometry, k: usize, focus: Option<&str>) -> El {
    const W: f32 = 230.0;
    let tip = columns::tip("wackchatter/features", W);
    let tip = match geo.cols[k] {
        Column::Quiet { first, days } => {
            let from = page.days.get(first).map(|d| d.date.as_str()).unwrap_or("");
            let to = page.days.get(first + days - 1).map(|d| d.date.as_str()).unwrap_or(from);
            tip.child(text(format!("{} – {}", format::short_date(from), format::short_date(to))).font(theme::LABEL).color(theme::dim()))
                .child(text(format!("{days} quiet days")).font(theme::SMALL_STAT).color(theme::bright()).mt(6.0).mb(10.0))
                .child(text("no usage").font(theme::LABEL).color(theme::soft()))
        }
        Column::Day(i) => {
            let day = &page.days[i];
            let mut order: Vec<(usize, i64)> = day
                .by_feature
                .iter()
                .copied()
                .enumerate()
                .filter(|(_, v)| *v > 0)
                .collect();
            order.sort_by_key(|x| std::cmp::Reverse(x.1));
            let mut rows = col().gap(7.0);
            for (j, v) in order {
                let f = &page.features[j];
                let color = feature_color(&f.name);
                let dim = focus.is_some_and(|x| x != f.name);
                rows = rows.child(
                    row()
                        .items_center()
                        .gap(10.0)
                        .opacity(if dim { 0.35 } else { 1.0 })
                        .opacity_motion(motion::GLIDE)
                        .child(dot(6.0, color))
                        .child(text(feature_label(&f.name)).font(theme::LABEL).color(theme::soft()).grow(1.0))
                        .child(text(format::tokens(v)).font(theme::MONO_SM).color(theme::text())),
                );
            }
            let mut tip = tip
                .child(text(format::day_label(&day.date)).font(theme::LABEL).color(theme::dim()))
                .child(
                    text(format!("{} tokens", format::tokens(day.tokens)))
                        .font(theme::TIP_NUM)
                        .color(theme::bright())
                        .mt(6.0)
                        .mb(12.0),
                )
                .child(rows);
            if day.estimated > 0 {
                tip = tip.child(text(format!("+{} estimated", format::tokens(day.estimated))).font(theme::LABEL).color(theme::dim()).mt(8.0));
            }
            tip
        }
    };
    columns::place(tip, geo, k, W)
}

fn feature_section(s: &State, _lib: &WackChatterLibrary, page: &WackChatterRange) -> El {
    let geo = Geometry::new(feature_columns(page));
    let dates: Vec<String> = page.days.iter().map(|d| d.date.clone()).collect();
    let max = page.days.iter().map(|d| d.tokens).max().unwrap_or(0);
    let focus = s.wackchatter.focus.as_deref().filter(|f| page.features.iter().any(|x| x.name == *f));
    let mut section = col().key("wackchatter/features").w_full().px(GUTTER).pt(46.0);
    let legend = row().gap(16.0).flex_wrap().children(page.features.iter().map(|f| {
        let color = feature_color(&f.name);
        let dim = focus.is_some_and(|x| x != f.name);
        let name = f.name.clone();
        row()
            .key(format!("wackchatter/legend/{}", f.name))
            .items_center()
            .gap(7.0)
            .cursor(Cursor::Pointer)
            .role("button")
            .label(feature_label(&f.name))
            .opacity(if dim { 0.4 } else { 1.0 })
            .opacity_motion(motion::GLIDE)
            .on_press(move |s: &mut State, _: &mut rune::Tx| {
                s.wackchatter.focus = if s.wackchatter.focus.as_deref() == Some(name.as_str()) {
                    None
                } else {
                    Some(name.clone())
                };
            })
            .child(theme::glow(dot(6.0, color), color, 6.0))
            .child(text(feature_label(&f.name)).font(theme::LABEL).color(theme::soft()))
    }));
    section = section.child(
        row()
            .w_full()
            .items_center()
            .justify_between()
            .gap(16.0)
            .flex_wrap()
            .child(
                row().items_center().gap(8.0)
                    .child(text("the work behind your stories").font(theme::CAPTION).color(theme::dim()))
                    .child(text("tokens a day, by feature").font(theme::LABEL).color(theme::mute())),
            )
            .child(legend),
    );
    if geo.cols.is_empty() {
        return section.child(text("no measured usage in this range").font(theme::LABEL).color(theme::dim()).mt(20.0));
    }
    let scale = Scale::new(max as f64);
    let hover = s.wackchatter.hover_day.filter(|&k| k < geo.cols.len());
    let mut plot = el()
        .key("wackchatter/feature-plot")
        .w_full()
        .h(CHART_H)
        .child(columns::grid("wackchatter/features", &scale, CHART_H));
    if let Some(k) = hover {
        plot = plot.child(columns::band("wackchatter/features", &geo, CHART_H, k));
    }
    plot = plot
        .children(columns::quiet("wackchatter/features", &geo, CHART_H, &dates))
        .children(feature_bars(page, &geo, scale.top, focus));
    if let Some(k) = hover {
        let total = match geo.cols[k] {
            Column::Day(i) => page.days[i].tokens as f64,
            Column::Quiet { .. } => 0.0,
        };
        plot = plot
            .child(columns::lit("wackchatter/features", &geo, CHART_H, &scale, total, k))
            .child(feature_tip(page, &geo, k, focus));
    }
    plot = plot.child(columns::pointer("wackchatter/features", &geo, CHART_H, set_day));
    section.child(
        row()
            .w_full()
            .mt(18.0)
            .gap(12.0)
            .child(columns::ticks("wackchatter/features", &scale, CHART_H, theme::axis(), Align::End))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(plot)
                    .child(columns::x_axis("wackchatter/features", &geo, &dates)),
            ),
    )
}

/// What the calls were for: a bar and its figures for each feature.
pub(super) fn feature_rows(s: &State, features: &[WackFeature]) -> Vec<El> {
    let max = features.iter().map(|f| f.tokens).max().unwrap_or(1).max(1);
    let mut rows = vec![
        row()
            .w_full()
            .items_center()
            .gap(8.0)
            .child(text("what the calls were for").font(theme::CAPTION).color(theme::dim()))
            .child(text(format!("{} feature{}", features.len(), if features.len() == 1 { "" } else { "s" })).font(theme::LABEL).color(theme::mute())),
    ];
    for f in features {
        let color = feature_color(&f.name);
        let frac = (f.tokens as f32 / max as f32).clamp(0.015, 1.0);
        let label = feature_label(&f.name);
        rows.push(
            row()
                .key(format!("wackchatter/feature-row/{}", f.name))
                .w_full()
                .items_center()
                .h(30.0)
                .gap(12.0)
                .child(dot(7.0, color))
                .child(text(label).font(theme::LABEL).color(theme::text()).w(150.0).truncate())
                .child(
                    row()
                        .grow(1.0)
                        .h(6.0)
                        .radius(3.0)
                        .fill(Color::WHITE.alpha(0.04))
                        .child(
                            el()
                                .h_full()
                                .w_frac(frac)
                                .radius(3.0)
                                .fill(color)
                                .drop_shadow(0.0, 0.0, 10.0, color.alpha(0.5)),
                        ),
                )
                .child(
                    col()
                        .w(80.0)
                        .items_end()
                        .child(
                            figure(
                                format!("wackchatter/feature/{}", f.name),
                                format::tokens(s.counted(&format!("wackchatter/feature/{}", f.name), f.tokens as f64).round() as i64),
                                format::tokens(f.tokens),
                                theme::LABEL,
                                theme::bright(),
                            ),
                        )
                        .children((f.estimated > 0).then(|| {
                            text(format!("+{} est.", format::tokens(f.estimated))).font(theme::MONO_XXS).color(theme::dim())
                        })),
                )
                .child(
                    text(format!("{} {}", format::grouped(f.calls), if f.calls == 1 { "call" } else { "calls" }))
                        .font(theme::MONO_XS)
                        .color(theme::dim())
                        .w(74.0),
                ),
        );
    }
    rows
}

fn feature_table(s: &State, page: &WackChatterRange) -> Vec<El> {
    if page.features.is_empty() {
        return vec![
            row().items_center().gap(8.0)
                .child(text("what the calls were for").font(theme::CAPTION).color(theme::dim()))
                .child(text("no recorded calls in this range").font(theme::LABEL).color(theme::mute())),
        ];
    }
    let mut rows = feature_rows(s, &page.features);
    let known = page.outcomes.completed + page.outcomes.cancelled + page.outcomes.failed;
    let pct = if known > 0 {
        format!("{:.1}%", s.counted("wackchatter/outcome", page.outcomes.completed as f64 / known as f64 * 100.0))
    } else {
        "—".into()
    };
    rows.push(
        row()
            .w_full()
            .items_baseline()
            .gap(20.0)
            .mt(18.0)
            .child(text(format!("{} completed", pct)).font(theme::CAPTION).color(green()))
            .child(text(format!("{} cancelled", format::grouped(page.outcomes.cancelled))).font(theme::MONO_SM).color(amber()))
            .child(text(format!("{} failed", format::grouped(page.outcomes.failed))).font(theme::MONO_SM).color(red()))
            .child(text(format!("{} calls", format::grouped(page.generations))).font(theme::LABEL).color(theme::dim())),
    );
    rows
}

// ---------------------------------------------------------------------------
// Who's doing the writing

fn model_tracks() -> [GridTrack; 7] {
    [
        GridTrack::new(22.0, 0.0),
        GridTrack::new(150.0, 1.3),
        GridTrack::new(120.0, 1.0),
        GridTrack::new(62.0, 0.0),
        GridTrack::new(54.0, 0.0),
        GridTrack::new(60.0, 0.0),
        GridTrack::new(58.0, 0.0),
    ]
}

pub(super) fn model_table(title: String, models: &[WackModelRow]) -> El {
    let tints = marks::Tints::new(models.iter().map(|m| m.model.as_str()));
    let max = models.first().map(|m| m.swipes).unwrap_or(0).max(1);
    let mut rows = vec![row()
        .w_full()
        .grid_columns(&model_tracks())
        .gap(12.0)
        .h(22.0)
        .items_center()
        .child(text(""))
        .child(text("model").font(theme::LABEL).color(theme::dim()))
        .child(text("share of swipes").font(theme::LABEL).color(theme::dim()))
        .child(text("swipes").font(theme::LABEL).color(theme::dim()).justify_end())
        .child(text("kept").font(theme::LABEL).color(theme::dim()).justify_end())
        .child(text("latency").font(theme::LABEL).color(theme::dim()).justify_end())
        .child(text("speed").font(theme::LABEL).color(theme::dim()).justify_end())];
    for (i, m) in models.iter().enumerate() {
        let (family, frank) = tints.of(&m.model);
        let color = tints.color(&m.model);
        let frac = (m.swipes as f32 / max as f32).clamp(0.015, 1.0);
        let kept = if m.swipes > 0 { format!("{:.0}%", m.kept as f64 / m.swipes as f64 * 100.0) } else { "—".into() };
        let kept_color = if m.swipes == 0 {
            theme::dim()
        } else {
            let r = m.kept as f64 / m.swipes as f64;
            if r >= 0.8 { green() } else if r < 0.65 { amber() } else { theme::soft() }
        };
        let latency = if m.timed_swipes > 0 {
            format!("{:.1}s", m.total_ms / m.timed_swipes as f64 / 1000.0)
        } else {
            "—".into()
        };
        let speed = if m.total_ms > 0.0 {
            format!("{:.0} t/s", m.timed_tokens as f64 / (m.total_ms / 1000.0))
        } else {
            "—".into()
        };
        rows.push(
            row()
                .key(format!("wackchatter/model-row/{}", m.model))
                .w_full()
                .grid_columns(&model_tracks())
                .gap(12.0)
                .h(31.0)
                .items_center()
                .child(marks::rank_tile(i + 1, family, frank))
                .child(text(m.model.clone()).font(theme::LABEL).color(tints.text(&m.model)).truncate())
                .child(
                    row()
                        .h(6.0)
                        .radius(3.0)
                        .fill(Color::WHITE.alpha(0.04))
                        .child(
                            marks::family_fill(el(), family, frank)
                                .h_full()
                                .radius(3.0)
                                .w_frac(frac)
                                .drop_shadow(0.0, 0.0, 10.0, color.alpha(0.55)),
                        ),
                )
                .child(text(format::grouped(m.swipes)).font(theme::LABEL).color(theme::bright()).justify_end())
                .child(text(kept).font(theme::MONO_XS).color(kept_color).justify_end())
                .child(text(latency).font(theme::MONO_XS).color(theme::soft()).justify_end())
                .child(text(speed).font(theme::MONO_XS).color(theme::soft()).justify_end()),
        );
    }
    col()
        .key("wackchatter/models")
        .grow(1.45)
        // Its columns at their narrowest; any less and it wraps instead.
        .min_w(600.0)
        .child(
            row().items_center().gap(8.0)
                .child(text(title).font(theme::CAPTION).color(theme::dim()))
                .child(text(format!("{} models", models.len())).font(theme::LABEL).color(theme::mute())),
        )
        .child(row().w_full().mt(12.0).child(col().w_full().children(rows)))
}

fn writing_section(s: &State, _lib: &WackChatterLibrary, page: &WackChatterRange) -> El {
    row()
        .key("wackchatter/writing")
        .w_full()
        .px(GUTTER)
        .pt(46.0)
        .gap(48.0)
        .flex_wrap()
        .child(model_table("who's doing the writing".into(), &page.models))
        .child(
            col().grow(1.0).min_w(360.0).pt(34.0).children(feature_table(s, page)),
        )
}

// ---------------------------------------------------------------------------
// When you play / how you play

fn hour_color(h: usize, peak: Option<u8>, accent: Color) -> Color {
    if peak == Some(h as u8) {
        Color::WHITE
    } else if !(6..22).contains(&h) {
        blue()
    } else {
        accent
    }
}

fn set_hour(s: &mut State, h: Option<u8>) {
    if s.wackchatter.hover_hour != h {
        s.wackchatter.hover_hour = h;
    }
}

/// When messages were sent. `accent` colours the day's hours; the night's
/// are blue.
pub(super) fn when_section(s: &State, title: &'static str, when: &WackWhen, accent: Color) -> El {
    let wd = when.best_weekday.map(|d| weekday_plural(d as usize)).unwrap_or("—");
    let peak = when.peak_hour.map(|h| format!("{h:02}:00")).unwrap_or_else(|| "—".into());
    let night = format!("{:.0}%", when.night_share * 100.0);
    let mut col_el = col().key("wackchatter/when").grow(1.2).min_w(460.0);
    col_el = col_el.child(text(title).font(theme::CAPTION).color(theme::dim()));
    if when.dated_messages > 0 {
        col_el = col_el.child(
            row()
                .mt(12.0)
                .items_baseline()
                .gap(8.0)
                .flex_wrap()
                .child(text("mostly on").font(theme::NAME_STAT).color(theme::bright()))
                .child(text(wd).font(theme::NAME_STAT).color(accent).text_shadow(0.0, 0.0, 14.0, accent.alpha(0.5)))
                .child(text("around").font(theme::NAME_STAT).color(theme::soft()))
                .child(text(peak).font(theme::NAME_STAT).color(blue()).text_shadow(0.0, 0.0, 14.0, blue().alpha(0.6)))
                .child(text(format!("{night} between 22:00 and 06:00")).font(theme::LABEL).color(theme::dim())),
        );
    } else {
        col_el = col_el.child(
            text("no messages in this range")
                .font(theme::NAME_STAT)
                .color(theme::dim())
                .mt(12.0),
        );
    }
    let max = when.hours.iter().copied().max().unwrap_or(0).max(1) as f32;
    let hover = s.wackchatter.hover_hour;
    let mut hours = row()
        .key("wackchatter/hours")
        .w_full()
        .items_end()
        .gap(4.0)
        .h(HOUR_H);
    for h in 0..24 {
        let v = when.hours[h];
        let frac = (v as f32 / max).max(if v > 0 { 0.02 } else { 0.0 });
        let color = hour_color(h, when.peak_hour, accent);
        let mut bar = col()
            .key(format!("wackchatter/hour/{h}"))
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .justify_end()
            .cursor(Cursor::Crosshair)
            .on_hover_change(move |s: &mut State, inside, _tx| {
                if inside {
                    set_hour(s, Some(h as u8));
                } else if s.wackchatter.hover_hour == Some(h as u8) {
                    set_hour(s, None);
                }
            });
        if v > 0 {
            bar = bar.child(
                el()
                    .w_full()
                    .h_frac(frac)
                    .min_h(2.0)
                    .radius(5.0)
                    .fill(color)
                    .drop_shadow(0.0, 0.0, 14.0, color.alpha(0.4))
                    .opacity(if hover.is_some_and(|x| x != h as u8) { 0.35 } else { 1.0 })
                    .opacity_motion(motion::GLIDE),
            );
        }
        hours = hours.child(bar);
    }
    let mut plot = col().key("wackchatter/hour-plot").w_full().mt(20.0).child(hours);
    // As wide as the bars, whatever each label needs.
    let mut labels = row().w_full().grid_columns(&[GridTrack::new(0.0, 1.0); 24]).gap(4.0).mt(8.0);
    for h in 0..24 {
        let label = if h % 3 == 0 { format!("{h:02}") } else { String::new() };
        labels = labels.child(
            text(label)
                .font(theme::MONO_XS)
                .color(if when.peak_hour == Some(h as u8) { theme::bright() } else { theme::dim() })
                .align(Align::Center),
        );
    }
    plot = plot.child(labels);
    if let Some(h) = hover {
        let v = when.hours.get(h as usize).copied().unwrap_or(0);
        let share = if when.dated_messages > 0 { v as f64 / when.dated_messages as f64 * 100.0 } else { 0.0 };
        let x = (h as f32 + 0.5) / 24.0;
        let tip = columns::tip("wackchatter/hours", 180.0)
            .child(text(format!("{:02}:00 – {:02}:00", h, (h + 1) % 24)).font(theme::LABEL).color(theme::dim()))
            .child(text(format!("{} messages", format::grouped(v))).font(theme::TIP_NUM).color(theme::bright()).mt(5.0))
            .child(text(format!("{share:.1}% of your messages")).font(theme::LABEL).color(theme::dim()).mt(6.0));
        plot = plot.child(tip.absolute_frac(x, 0.0).ml(if x > 0.6 { -196.0 } else { 16.0 }).mt(4.0));
    }
    col_el.child(plot)
}

/// The range's streaks and days.
fn streaks(s: &State, when: &WackWhen) -> El {
    let streak = |key: &str, n: i64| {
        stat_block(
            s,
            key,
            format!("{} days", n),
            format!("{} days", s.counted(key, n as f64).round() as i64),
            theme::bright(),
            if key == "wackchatter/current" { "current streak" } else { "longest streak" },
        )
    };
    row().key("wackchatter/streaks").w_full().justify_between().gap(16.0).flex_wrap()
        .child(streak("wackchatter/current", when.current_streak))
        .child(streak("wackchatter/longest", when.longest_streak))
        .child(stat_block(
            s,
            "wackchatter/active",
            format!("{} of {}", format::grouped(when.active_days), format::grouped(when.range_days.max(1))),
            format!(
                "{} of {}",
                s.counted("wackchatter/active", when.active_days as f64).round() as i64,
                format::grouped(when.range_days.max(1))
            ),
            theme::bright(),
            "active days",
        ))
        .child(match when.busiest_day.as_ref() {
            Some((d, n)) => stat_block(
                s,
                "wackchatter/busiest",
                format::short_date(d),
                format::short_date(d),
                theme::bright(),
                &format!("busiest day · {} messages", format::grouped(*n)),
            ),
            None => stat_block(s, "wackchatter/busiest", "—".into(), "—".into(), theme::bright(), "busiest day"),
        })
}

fn stat_block(s: &State, key: &str, settled: String, shown: String, color: Color, label: &str) -> El {
    let _ = s;
    col()
        .key(key)
        .child(figure(format!("{key}/value"), shown, settled, theme::SMALL_STAT, color))
        .child(text(label.to_string()).font(theme::LABEL).color(theme::dim()).mt(7.0))
}

fn ring(pct: f64, color: Color) -> El {
    let size = 34.0f32;
    let r = 14.0f32;
    let c = size / 2.0;
    let mut ring = el().size(size, size);
    ring = ring.child(
        canvas(Shape::new().stroke_path(&circle_arc(c, r, 0.0, std::f32::consts::TAU, 48), 3.0, LineCap::Round, Color::WHITE.alpha(0.08)))
            .size(size, size)
            .absolute(0.0, 0.0),
    );
    if pct > 0.0 {
        ring = ring.child(
            theme::glow(
                canvas(Shape::new().stroke_path(&circle_arc(c, r, -FRAC_PI_2, -FRAC_PI_2 + std::f32::consts::TAU * pct as f32, 32), 3.0, LineCap::Round, color))
                    .size(size, size)
                    .absolute(0.0, 0.0),
                color.alpha(0.8),
                5.0,
            ),
        );
    }
    ring
}

fn circle_arc(c: f32, r: f32, from: f32, to: f32, steps: usize) -> Path {
    let mut p = Path::new();
    for k in 0..=steps {
        let t = from + (to - from) * k as f32 / steps as f32;
        let pt = [c + r * t.cos(), c + r * t.sin()];
        p = if k == 0 { p.move_to(pt) } else { p.line_to(pt) };
    }
    p
}

fn bubble(text_value: String, color: Color, width: f32, align_right: bool) -> El {
    let mut r = row().w_full();
    if align_right {
        r = r.justify_end();
    }
    r.child(
        text(text_value)
            .font(theme::BODY)
            .color(theme::bright())
            .px(16.0)
            .py(12.0)
            .radius(18.0)
            .fill(color.alpha(0.14))
            .w_frac(width.clamp(0.05, 1.0))
            .min_w(180.0)
            .truncate(),
    )
}

/// How the two sides write: their lengths, the rerolls and the reasoning.
/// `them` names a character; the page speaks of all of them.
pub(super) fn how_you_write(s: &State, title: &'static str, h: &WackHabits, aura: Color, them: Option<&str>) -> El {
    let them_label = them.unwrap_or("them");
    let writes = them.map_or_else(|| "they write".to_string(), |name| format!("{name} writes"));
    let you = h.avg_user_chars.round() as i64;
    let them = h.avg_reply_chars.round() as i64;
    let ratio = if h.avg_user_chars > 0.0 { h.avg_reply_chars / h.avg_user_chars } else { 0.0 };
    let max_chars = you.max(them).max(1) as f32;
    let reroll_pct = if h.replies > 0 { h.rerolled_replies as f64 / h.replies as f64 } else { 0.0 };
    let reason_pct = if h.swipes > 0 { h.reasoning_swipes as f64 / h.swipes as f64 } else { 0.0 };
    let mut reroll = row().items_center().gap(12.0).child(
        figure(
            "wackchatter/reroll/value",
            format!("{:.0}%", s.counted("wackchatter/reroll", reroll_pct * 100.0)),
            format!("{:.0}%", reroll_pct * 100.0),
            theme::CARD_STAT,
            theme::bright(),
        ),
    );
    let lit = (reroll_pct * 5.0).round() as usize;
    let mut dots = row().gap(5.0);
    for i in 0..5 {
        let on = i < lit;
        dots = dots.child(
            el()
                .size(9.0, 9.0)
                .radius(5.0)
                .fill(if on { lime() } else { Color::WHITE.alpha(0.12) })
                .drop_shadow(0.0, 0.0, if on { 8.0 } else { 0.0 }, lime().alpha(0.6)),
        );
    }
    reroll = reroll.child(dots);
    let reason = row().items_center().gap(12.0)
        .child(ring(reason_pct, violet()))
        .child(
            col()
                .child(
                    figure(
                        "wackchatter/reason/value",
                        format!("{:.0}%", s.counted("wackchatter/reason", reason_pct * 100.0)),
                        format!("{:.0}%", reason_pct * 100.0),
                        theme::CARD_STAT,
                        theme::bright(),
                    ),
                )
                .child(text("of swipes reasoned first").font(theme::LABEL).color(theme::dim()).mt(7.0)),
        );
    col().key("wackchatter/habits").grow(1.0).min_w(400.0)
        .child(text(title).font(theme::CAPTION).color(theme::dim()))
        .child(
            col().gap(10.0).mt(18.0)
                .child(bubble(format!("you · {} characters", format::grouped(you)), lime(), you as f32 / max_chars, true))
                .child(bubble(format!("{them_label} · {} characters, on average", format::grouped(them)), aura, them as f32 / max_chars, false)),
        )
        .child(
            row().items_baseline().gap(8.0).mt(12.0).flex_wrap()
                .child(text(writes).font(theme::CAPTION).color(theme::dim()))
                .child(text(format!("{ratio:.1}×")).font(theme::NAME_STAT).color(theme::bright()))
                .child(text("as much as you").font(theme::CAPTION).color(theme::dim()))
                .child(text(format!("· longest reply {}", format::grouped(h.longest_reply_chars))).font(theme::LABEL).color(theme::dim())),
        )
        .child(
            row().mt(22.0).gap(36.0).flex_wrap()
                .child(
                    col().child(reroll).child(
                        text(format!("of replies rerolled · {} rerolls", format::grouped(h.rerolls)))
                            .font(theme::LABEL)
                            .color(theme::dim())
                            .mt(7.0),
                    ),
                )
                .child(reason),
        )
}

fn habits_section(s: &State, lib: &WackChatterLibrary, page: &WackChatterRange) -> El {
    let h = &lib.habits;
    let aura = lib
        .top_character
        .as_deref()
        .map(|id| character_color(Some(lib), id))
        .or_else(|| page.cast.first().map(|c| character_color(Some(lib), &c.character_id)))
        .unwrap_or(lime());
    let stat = |key: &str, settled: String, shown: String, label: &str| stat_block(s, key, settled, shown, theme::bright(), label);
    closed_by(
        how_you_write(s, "how you play", h, aura, None),
        row().key("wackchatter/chat-counts").w_full().justify_between().gap(16.0).flex_wrap()
            .child(stat("wackchatter/branched", h.branched_chats.to_string(), s.counted("wackchatter/branched", h.branched_chats as f64).round().to_string(), "branched chats"))
            .child(stat("wackchatter/deleted", h.deleted_chats.to_string(), s.counted("wackchatter/deleted", h.deleted_chats as f64).round().to_string(), "chats in the trash"))
            .child(stat("wackchatter/cocreator", h.co_creator_sessions.to_string(), s.counted("wackchatter/cocreator", h.co_creator_sessions as f64).round().to_string(), "co-creator sessions"))
            .child(stat("wackchatter/longest_chat", format::grouped(h.longest_chat_messages), format::grouped(s.counted("wackchatter/longest_chat", h.longest_chat_messages as f64).round() as i64), "longest chat · messages")),
    )
}

/// A column with its figures on the floor. Side by side the two columns are
/// as tall as each other, so their last rows share a line whatever is above.
fn closed_by(column: El, figures: El) -> El {
    column.child(el().grow(1.0).min_h(20.0)).child(figures)
}

fn play_section(s: &State, lib: &WackChatterLibrary, page: &WackChatterRange) -> El {
    row()
        .key("wackchatter/play")
        .w_full()
        .px(GUTTER)
        .pt(46.0)
        .pb(60.0)
        .gap(44.0)
        .flex_wrap()
        .child(closed_by(when_section(s, "when you play", &page.when, lime()), streaks(s, &page.when)))
        .child(habits_section(s, lib, page))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_known_feature_has_its_own_name_and_colour() {
        let order = tt_core::pages::wackchatter::FEATURE_ORDER;
        assert_eq!(FEATURES.map(|f| f.0), order);
        let colors: std::collections::HashSet<u32> = FEATURES.iter().map(|f| f.2).collect();
        assert_eq!(colors.len(), order.len());
    }
}
