//! The leaderboard: overtakes, Big 6 seats won and lost, debuts, records and
//! first sightings, newest first, each with its drawn glyph. A model's
//! overtakes on one day are one line that opens onto each pass.

use std::f32::consts::PI;

use rune::{Align, Color, Cursor, El, GridTrack, Span, TextStyle, col, rich, row, text};
use tt_core::pages::models::{FeedEvent, FeedItem, FeedKind};

use crate::format;
use crate::state::State;
use crate::theme;
use crate::widgets::glyphs::{self, Move};
use crate::widgets::marks::Tints;
use crate::widgets::share_bars;

/// The height of the top six beside it, as TT1's leaderboard was, and the
/// 8 points its heading sits closer.
const HEIGHT: f32 = share_bars::HEIGHT + 8.0;

/// The type a line is set in: full size, or a step down where a narrow
/// window would cut the sentences short.
#[derive(Clone, Copy)]
struct Type {
    words: TextStyle,
    figures: TextStyle,
    date_w: f32,
}

/// `roomy` is whether the window has the width for full-size lines.
pub fn view(items: &[FeedItem], tints: &Tints, open: &std::collections::HashSet<String>, roomy: bool) -> El {
    let ty = if roomy {
        Type { words: theme::CAPTION, figures: theme::MONO_SM, date_w: 46.0 }
    } else {
        Type { words: theme::LABEL, figures: theme::MONO_XS, date_w: 42.0 }
    };
    let mut list = col().key("feed/list").w_full();
    if items.is_empty() {
        list = list.child(text("no leaderboard moves in this period").font(theme::CAPTION).color(theme::dim()).my(12.0));
    }
    for item in items {
        list = list.child(match item {
            FeedItem::One(e) => one(e, tints, ty),
            FeedItem::Group { model, date, passes } => group(item.key(), model, date, passes, tints, open, ty),
        });
    }
    col()
        .key("feed")
        .w_full()
        .h(HEIGHT)
        .scroll(rune::ScrollSpec::default())
        // The list fades out at its foot, as the mockup's does.
        .mask_linear(PI, [(0.0, 1.0), (0.76, 1.0), (1.0, 0.0)])
        .child(list)
}

fn line(ty: Type) -> El {
    row()
        .w_full()
        .items_center()
        .gap(10.0)
        .px(8.0)
        .py(5.5)
        .radius(8.0)
        .hover_fill(Color::WHITE.alpha(0.035))
        .cursor(Cursor::Pointer)
        .grid_columns(&[GridTrack::fixed(28.0), GridTrack::new(0.0, 1.0), GridTrack::auto(), GridTrack::fixed(ty.date_w)])
}

fn date(d: &str, ty: Type) -> El {
    text(format::short_date(d)).font(ty.figures).color(theme::axis()).align(Align::End)
}

fn kind_glyph(kind: FeedKind) -> Move {
    match kind {
        FeedKind::Overtake => Move::Overtake,
        FeedKind::Promotion | FeedKind::Debut => Move::Up,
        FeedKind::Demotion => Move::Down,
        FeedKind::Record => Move::Record,
        FeedKind::FirstSeen => Move::Seen,
    }
}

/// "<model> <what it did> <other>", the two names in their colours.
fn sentence(e: &FeedEvent, tints: &Tints, ty: Type) -> El {
    let other = e.other.as_deref();
    let (verb, tail): (String, Option<String>) = match e.kind {
        FeedKind::Overtake => (" passed ".into(), other.map(|o| format!("{o} for #{}", e.rank.unwrap_or(0)))),
        FeedKind::Promotion => (
            format!(" takes big 6 seat #{}{}", e.rank.unwrap_or(0), if other.is_some() { " from " } else { "" }),
            other.map(String::from),
        ),
        FeedKind::Demotion => match other {
            Some(o) => (" loses its big 6 seat to ".into(), Some(o.to_string())),
            None => (" drops out of the big 6".into(), None),
        },
        FeedKind::Debut => (format!(" enters the top 5 at #{}", e.rank.unwrap_or(0)), None),
        FeedKind::Record => (" new daily peak".into(), None),
        FeedKind::FirstSeen => (" first sighting".into(), None),
    };
    let mut s = e.model.clone();
    let mut spans = vec![Span::new(0, s.len()).color(tints.text(&e.model))];
    s.push_str(&verb);
    if let (Some(tail), Some(o)) = (tail, other) {
        let start = s.len();
        s.push_str(&tail);
        spans.push(Span::new(start, start + o.len()).color(tints.text(o)));
    }
    rich(s, spans).font(ty.words).color(theme::figure()).truncate()
}

fn stat(e: &FeedEvent, ty: Type) -> El {
    let (label, color) = match e.kind {
        FeedKind::Overtake => (format!("+{}", format::tokens(e.tokens)), theme::gain()),
        FeedKind::Demotion => match e.tenure_days {
            Some(d) => (format!("after {d}d"), theme::figure()),
            None => (format::tokens(e.tokens), theme::figure()),
        },
        FeedKind::Record => (format!("{}/d", format::tokens(e.tokens)), theme::figure()),
        _ => (format::tokens(e.tokens), theme::figure()),
    };
    text(label).font(ty.figures).color(color)
}

fn one(e: &FeedEvent, tints: &Tints, ty: Type) -> El {
    let a = tints.color(&e.model);
    let b = e.other.as_deref().map(|o| tints.color(o)).unwrap_or(theme::dim());
    let model = e.model.clone();
    line(ty)
        .key(format!("feed/{}", FeedItem::One(e.clone()).key()))
        .on_press(move |s: &mut State| s.open_card(model.clone()))
        .child(glyphs::feed(kind_glyph(e.kind), a, b))
        .child(sentence(e, tints, ty))
        .child(stat(e, ty))
        .child(date(&e.date, ty))
}

fn group(key: String, model: &str, day: &str, passes: &[FeedEvent], tints: &Tints, open: &std::collections::HashSet<String>, ty: Type) -> El {
    let is_open = open.contains(&key);
    let lead = passes.iter().map(|p| p.tokens).max().unwrap_or(0);
    let head = format!("{model} passed {} models ", passes.len());
    let chevron = if is_open { "▾" } else { "▸" };
    let sentence = rich(
        format!("{head}{chevron}"),
        vec![
            Span::new(0, model.len()).color(tints.text(model)),
            Span::new(head.len(), head.len() + chevron.len()).color(theme::dim()),
        ],
    )
    .font(ty.words)
    .color(theme::figure())
    .truncate();
    let toggle = key.clone();
    let mut block = col().key(format!("feed/{key}")).w_full().child(
        line(ty)
            .key(format!("feed/{key}/line"))
            .role("button")
            .on_press(move |s: &mut State| {
                if !s.models.open.remove(&toggle) {
                    s.models.open.insert(toggle.clone());
                }
            })
            .child(glyphs::feed(Move::Overtake, tints.color(model), theme::dim()))
            .child(sentence)
            .child(text(format!("+{}", format::tokens(lead))).font(ty.figures).color(theme::gain()))
            .child(date(day, ty)),
    );
    if is_open {
        block = block.child(col().key(format!("feed/{key}/passes")).gap(5.0).ml(46.0).mt(1.0).mb(6.0).children(passes.iter().map(
            |p| {
                let other = p.other.clone().unwrap_or_default();
                row()
                    .key(format!("feed/{key}/pass/{other}"))
                    .gap(10.0)
                    .child(text("passed").font(ty.words).color(theme::dim()))
                    .child(text(other.clone()).font(ty.words).color(tints.text(&other)))
                    .child(text(format!("+{}", format::tokens(p.tokens))).font(ty.figures).color(theme::gain()))
            },
        )));
    }
    block
}
