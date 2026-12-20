//! A WackChatter character's card, the model card's shape for someone you
//! talk to: their portrait, what the two of you have written, the record
//! behind it, replies day by day, the models that voiced them and who you
//! were with them. Everything takes their aura.

use rune::{Align, Color, Cursor, Cx, El, SurfaceFit, col, el, row, text};
use tt_core::pages::character_card::CharacterCard;
use tt_core::pages::wackchatter::{WackCharacter, WackChatterLibrary, WackLibraryState};

use crate::format;
use crate::pages::model_card::heading;
use crate::pages::models::range_text;
use crate::pages::overview::waiting;
use crate::pages::wackchatter as page;
use crate::shell::{dot, figure, nav_word, rise};
use crate::state::{CharacterUi, PORTRAIT, State, WACKCHATTER_RANGES};
use crate::theme::{self, GUTTER};
use crate::widgets::daily_bars::{self, Layers, Series, Unit};
use crate::widgets::glyphs::{self, Fact};

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let w = &s.wackchatter;
    let (Some(ui), Some(lib)) = (w.card.as_ref(), w.library.as_deref()) else {
        // The page says what became of the library, or that it is on its way.
        return page::view(s, cx);
    };
    if lib.state != WackLibraryState::Ready || page::wrong_library(s, lib) {
        return page::view(s, cx);
    }
    let Some(who) = lib.characters.iter().find(|c| c.id == ui.character) else {
        return message(&page::character_name(Some(lib), &ui.character), "you haven't talked to them in this library".into());
    };
    let Some(card) = w.card_page() else {
        return match &w.error {
            Some(e) => message(&who.name, format!("couldn't read WackChatter: {e}")),
            None => waiting(s),
        };
    };
    let aura = theme::lift(page::character_color(Some(lib), &who.id));
    let body = col().key("character").w_full().child(head(s, lib, who, ui, card, aura));
    if card.messages() == 0 {
        return body.child(
            text("nothing between you in this range").font(theme::CAPTION).color(theme::dim()).px(GUTTER).pt(46.0).pb(60.0),
        );
    }
    body.child(rise(daily(ui, card, aura), 2)).child(rise(writing(s, who, card, aura), 3)).child(rise(
        row()
            .key("character/play")
            .w_full()
            .px(GUTTER)
            .pt(46.0)
            .pb(60.0)
            .gap(44.0)
            .flex_wrap()
            .child(page::when_section(s, "when you talk", &card.when, aura))
            .child(page::how_you_write(s, "how you two write", &card.habits, aura, Some(&who.name))),
        4,
    ))
}

fn back() -> El {
    text("← all characters")
        .key("character/back")
        .font(theme::CAPTION)
        .color(theme::dim())
        .hover_brightness(1.5)
        .cursor(Cursor::Pointer)
        .role("link")
        .on_press(|s: &mut State, tx: &mut rune::Tx| s.back_to_list(crate::state::Page::WackChatter, tx))
}

fn message(name: &str, says: String) -> El {
    col()
        .key("character/message")
        .px(GUTTER)
        .pt(30.0)
        .gap(14.0)
        .child(back())
        .child(text(name.to_string()).font(theme::CARD_TITLE).color(theme::bright()))
        .child(text(says).font(theme::CAPTION).color(theme::dim()))
}

/// Their portrait: the sharp one once it lands, the page's until then, and
/// their aura when the card has no picture.
fn portrait(s: &State, lib: &WackChatterLibrary, who: &WackCharacter, aura: Color) -> El {
    let (w, h) = (PORTRAIT.0 as f32, PORTRAIT.1 as f32);
    let frame = el().key("character/portrait").size(w, h).radius(16.0).drop_shadow(0.0, 0.0, 70.0, aura.alpha(0.34));
    let sharp = s
        .wackchatter
        .portrait
        .as_ref()
        .filter(|((l, id, version), _)| *l == lib.id && *id == who.id && *version == who.portrait_version)
        .map(|(_, px)| px);
    match sharp.or_else(|| page::portrait(s, lib, &who.id)) {
        Some(px) => frame.pixels_fit(px, SurfaceFit::Fill),
        None => frame.radial_gradient(
            [0.5, 0.32],
            [w * 1.2, h * 0.8],
            [(0.0, aura.alpha(0.4)), (0.45, aura.alpha(0.15)), (1.0, Color::srgb(0x070707))],
        ),
    }
}

/// The portrait, and beside it the name, the headline figures and the record.
fn head(s: &State, lib: &WackChatterLibrary, who: &WackCharacter, ui: &CharacterUi, card: &CharacterCard, aura: Color) -> El {
    let place = match card.rank {
        Some(n) => format!("#{n} of {} characters", card.cast),
        None => "no replies in this range".into(),
    };
    let ranges = row().gap(10.0).children(WACKCHATTER_RANGES.map(|r| {
        nav_word(
            format!("character/range/{}", r.label()),
            r.label(),
            ui.range == r,
            theme::NAV_SM,
            move |s: &mut State, _: &mut rune::Tx| s.set_character_range(r),
        )
    }));
    let title = col()
        .min_w(0.0)
        .child(
            text(who.name.clone())
                .key("character/name")
                .font(theme::CARD_TITLE)
                .color(theme::bright())
                .text_shadow(0.0, 0.0, 36.0, aura)
                .truncate(),
        )
        .child(
            row()
                .mt(14.0)
                .items_center()
                .gap(20.0)
                .child(text(place).font(theme::BODY).color(theme::soft()))
                .child(page::open_link(lib, Some(&who.id))),
        )
        .children(page::notice(s).map(|n| n.mt(10.0)));
    let beside = col()
        .grow(1.0)
        .min_w(0.0)
        .min_h(PORTRAIT.1 as f32)
        .justify_between()
        .gap(28.0)
        .child(rise(row().w_full().items_end().justify_between().gap(36.0).child(title).child(ranges.mb(-6.0)), 0))
        .child(rise(numbers(s, ui, card, aura), 1))
        .child(rise(facts(who, card, aura), 2));
    col()
        .key("character/head")
        .w_full()
        .px(GUTTER)
        .pt(30.0)
        .child(back())
        .child(
            row()
                .w_full()
                .mt(18.0)
                .gap(48.0)
                .items_start()
                .child(rise(portrait(s, lib, who, aura), 0))
                .child(beside),
        )
}

/// The figures that count when the card opens or its range moves, by key.
pub fn figures(card: &CharacterCard) -> Vec<(String, f64)> {
    let percent = |n: i64, of: i64| if of > 0 { n as f64 / of as f64 * 100.0 } else { 0.0 };
    let h = &card.habits;
    let mut out: Vec<(String, f64)> = vec![
        ("character/replies".into(), card.replies as f64),
        ("character/messages".into(), card.messages() as f64),
        ("character/chats".into(), card.chats as f64),
        ("character/cost".into(), card.cost_usd.unwrap_or(0.0)),
        ("character/share".into(), card.share * 100.0),
        // The sections shared with the page count under its keys.
        ("wackchatter/reroll".into(), percent(h.rerolled_replies, h.replies)),
        ("wackchatter/reason".into(), percent(h.reasoning_swipes, h.swipes)),
    ];
    out.extend(card.features.iter().map(|f| (format!("wackchatter/feature/{}", f.name), f.tokens as f64)));
    out
}

fn numbers(s: &State, ui: &CharacterUi, card: &CharacterCard, aura: Color) -> El {
    let count = |v: f64| format::grouped(v.round() as i64);
    let stat = |key: &str, v: f64, show: &dyn Fn(f64) -> String, label: String| {
        let shown = show(s.counted(&format!("character/{key}"), v));
        col()
            .key(format!("character/{key}"))
            .child(figure(format!("character/{key}/value"), shown, show(v), theme::CARD_STAT, theme::bright()))
            .child(text(label).font(theme::LABEL).color(theme::dim()).mt(9.0))
    };
    let spent = match (card.tokens, card.estimated_tokens) {
        (0, 0) => "est. cost".to_string(),
        (0, est) => format!("est. cost · {} estimated tokens", format::tokens(est)),
        (n, _) => format!("est. cost · {} tokens", format::tokens(n)),
    };
    let chats = match card.groups {
        0 => if card.chats == 1 { "chat".to_string() } else { "chats".to_string() },
        1 => "chats · 1 group".into(),
        n => format!("chats · {n} groups"),
    };
    let replies = count(s.counted("character/replies", card.replies as f64));
    row()
        .key("character/numbers")
        .w_full()
        .items_end()
        .justify_between()
        .gaps(20.0, 28.0)
        .flex_wrap()
        .child(
            col()
                .key("character/replies")
                .child(figure("character/replies/value", replies, format::grouped(card.replies), theme::CARD_HERO, theme::bright()))
                .child(text(format!("replies · {}", range_text(ui.range))).font(theme::LABEL).color(theme::dim()).mt(10.0)),
        )
        .child(stat(
            "messages",
            card.messages() as f64,
            &count,
            format!("messages · {} from you", format::grouped(card.user_messages)),
        ))
        .child(stat("chats", card.chats as f64, &count, chats))
        .child(stat("cost", card.cost_usd.unwrap_or(0.0), &|v| format::cost(card.cost_usd.map(|_| v)), spent))
        .child(
            row()
                .items_center()
                .gap(12.0)
                .child(glyphs::share_ring(card.share, aura))
                .child(stat("share", card.share * 100.0, &|v| format!("{v:.1}%"), "of every reply".into())),
        )
}

fn facts(who: &WackCharacter, card: &CharacterCard, aura: Color) -> El {
    let now = jiff::Timestamp::now().as_millisecond();
    let dash = || "—".to_string();
    let streak = match (card.when.current_streak, card.when.longest_streak) {
        (0, best) => format!("{best}d best"),
        (cur, best) => format!("{cur}d now · {best}d best"),
    };
    let peak = card.peak.and_then(|p| card.days.get(p));
    let items = [
        ("since", Fact::FirstRecorded, "together since", who.first_chat.map(page::since_text).unwrap_or_else(dash)),
        ("last", Fact::LastUsed, "last spoke", card.last_ts.map(|t| format::ago(t, now)).unwrap_or_else(dash)),
        ("streak", Fact::Streak, "streak", streak),
        (
            "peak",
            Fact::PeakDay,
            "busiest day",
            peak.map(|d| format!("{} · {}", format::short_date(&d.date), format::grouped(d.calls))).unwrap_or_else(dash),
        ),
        ("longest", Fact::LongestChat, "longest chat", format!("{} messages", format::grouped(card.longest_chat))),
    ];
    row().key("character/facts").w_full().justify_between().gaps(16.0, 24.0).flex_wrap().children(items.map(
        |(key, kind, label, value)| {
            row()
                .key(format!("character/fact/{key}"))
                .items_center()
                .gap(10.0)
                .child(glyphs::fact(kind, aura))
                .child(
                    col()
                        .child(text(label).font(theme::LABEL).color(theme::dim()))
                        .child(text(value).font(theme::CAPTION).color(theme::text()).mt(4.0)),
                )
        },
    ))
}

/// A chart layer's switch: a short line in the layer's colour before the word.
fn layer_switch(key: &str, label: &str, on: bool, swatch: Color, pick: fn(&mut CharacterUi)) -> El {
    row()
        .key(format!("character/layer/{key}"))
        .items_start()
        .child(el().w(14.0).h(2.0).radius(2.0).fill(swatch).drop_shadow(0.0, 0.0, 6.0, swatch).mt(11.0).mr(3.0))
        .child(nav_word(format!("character/layer/{key}/word"), label, on, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            if let Some(card) = s.wackchatter.card.as_mut() {
                pick(card);
            }
        }))
}

fn set_hover(s: &mut State, k: Option<usize>) {
    if let Some(card) = s.wackchatter.card.as_mut()
        && card.hover != k
    {
        card.hover = k;
    }
}

fn daily(ui: &CharacterUi, card: &CharacterCard, aura: Color) -> El {
    let line = aura.mix(Color::WHITE, 0.3);
    let days = card.when.active_days;
    let active = format!("{days} active day{} of {}", if days == 1 { "" } else { "s" }, format::grouped(card.when.range_days));
    let title = row()
        .items_center()
        .gap(8.0)
        .child(heading("daily replies"))
        .child(text(active).font(theme::LABEL).color(theme::mute()));
    col()
        .key("character/daily")
        .w_full()
        .px(GUTTER)
        .pt(46.0)
        .child(
            row().w_full().items_center().justify_between().child(title).child(
                row()
                    .gap(22.0)
                    .child(layer_switch("cum", "running total", ui.running_total, line, |c| c.running_total = !c.running_total))
                    .child(layer_switch("roll", "7-day average", ui.rolling, Color::WHITE, |c| c.rolling = !c.rolling)),
            ),
        )
        .child(daily_bars::view(
            &Series {
                days: &card.days,
                unit: Unit::Replies,
                columns: card.columns(),
                peak: card.peak,
                range: card.range,
                set_hover,
                detail: None,
            },
            aura,
            line,
            Layers { running_total: ui.running_total, rolling: ui.rolling },
            ui.hover,
        ))
}

/// The models that voiced them, beside who you were and what the calls did.
fn writing(s: &State, who: &WackCharacter, card: &CharacterCard, aura: Color) -> El {
    let mut side = col().key("character/side").grow(1.0).min_w(360.0).gap(34.0);
    if !card.personas.is_empty() {
        side = side.child(personas(card, &who.name, aura));
    }
    if !card.features.is_empty() {
        side = side.child(col().key("character/features").w_full().children(page::feature_rows(s, &card.features)));
    }
    row()
        .key("character/writing")
        .w_full()
        .px(GUTTER)
        .pt(46.0)
        .gap(48.0)
        .items_start()
        .flex_wrap()
        .child(page::model_table(format!("the models behind {}", who.name), &card.models))
        .child(side)
}

fn personas(card: &CharacterCard, name: &str, aura: Color) -> El {
    let max = card.personas.first().map_or(1, |p| p.messages).max(1) as f32;
    col()
        .key("character/personas")
        .w_full()
        .child(
            row()
                .items_center()
                .gap(8.0)
                .mb(8.0)
                .child(heading(&format!("who you are with {name}")))
                .child(text("your messages, by persona").font(theme::LABEL).color(theme::mute())),
        )
        .children(card.personas.iter().map(|p| {
            row()
                .key(format!("character/persona/{}", p.name))
                .w_full()
                .h(30.0)
                .items_center()
                .gap(12.0)
                .child(dot(7.0, aura))
                .child(text(p.name.clone()).font(theme::LABEL).color(theme::text()).w(150.0).truncate())
                .child(
                    row().grow(1.0).h(6.0).radius(3.0).fill(Color::WHITE.alpha(0.04)).child(
                        el().h_full()
                            .w_frac((p.messages as f32 / max).clamp(0.015, 1.0))
                            .radius(3.0)
                            .fill(aura)
                            .drop_shadow(0.0, 0.0, 10.0, aura.alpha(0.5)),
                    ),
                )
                .child(text(format::grouped(p.messages)).font(theme::LABEL).color(theme::bright()).w(60.0).align(Align::End))
        }))
}
