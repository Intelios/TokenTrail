//! A card's days (a model's or a project's tokens, a character's replies):
//! TT1's columns in its colour (`widgets/columns.rs`), with two layers off by default: the running
//! total (on its own right axis, with milestone marks) and the 7-day average.

use rune::{Align, Color, El, LineCap, Path, Shape, canvas, col, el, row, text};
use tt_core::pages::overview::Range;
use tt_core::pages::{CardDay, Column};

use crate::format;
use crate::state::State;
use crate::theme;
use crate::widgets::columns::{self, Geometry, Scale, VW};

const H: f32 = 250.0;

pub struct Layers {
    pub running_total: bool,
    pub rolling: bool,
}

/// What a chart's columns count.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Tokens,
    Replies,
}

impl Unit {
    fn of(self, d: &CardDay) -> i64 {
        match self {
            Unit::Tokens => d.tokens,
            Unit::Replies => d.calls,
        }
    }

    fn short(self, n: i64) -> String {
        match self {
            Unit::Tokens => format::tokens(n),
            Unit::Replies => format::grouped(n),
        }
    }

    fn exact(self, n: i64) -> String {
        match self {
            Unit::Tokens => format!("{} tokens", format::tokens_exact(n)),
            Unit::Replies => format!("{} {}", format::grouped(n), if n == 1 { "reply" } else { "replies" }),
        }
    }

    fn none(self) -> &'static str {
        match self {
            Unit::Tokens => "no usage",
            Unit::Replies => "no replies",
        }
    }

    /// The totals worth marking as the running total passes them.
    fn tiers(self) -> &'static [(f64, &'static str)] {
        match self {
            Unit::Tokens => &[
                (1e8, "100m"),
                (5e8, "500m"),
                (1e9, "1b"),
                (2e9, "2b"),
                (5e9, "5b"),
                (1e10, "10b"),
                (2e10, "20b"),
                (5e10, "50b"),
            ],
            Unit::Replies => &[
                (100.0, "100"),
                (500.0, "500"),
                (1e3, "1,000"),
                (2.5e3, "2,500"),
                (5e3, "5,000"),
                (1e4, "10,000"),
                (1e5, "100,000"),
            ],
        }
    }
}

/// What a card's chart draws.
pub struct Series<'a> {
    pub days: &'a [CardDay],
    pub unit: Unit,
    pub columns: Vec<Column>,
    pub peak: Option<usize>,
    pub range: Range,
    /// Where the hovered column goes.
    pub set_hover: fn(&mut State, Option<usize>),
    /// What a day's tooltip lists under its total (a project's models).
    pub detail: Option<&'a dyn Fn(usize) -> El>,
}

pub fn view(card: &Series, color: Color, text_color: Color, layers: Layers, hover: Option<usize>) -> El {
    let geo = Geometry::new(card.columns.clone());
    let days = card.days;
    if geo.cols.is_empty() {
        return col()
            .key("daily")
            .w_full()
            .h(H)
            .mt(26.0)
            .center()
            .child(text(format!("{} in this range", card.unit.none())).font(theme::LABEL).color(theme::dim()));
    }
    let dates: Vec<String> = days.iter().map(|d| d.date.clone()).collect();

    // The layers run over the calendar, idle days counted as the zeros they
    // are, and are read at each column's last day.
    let pts: Vec<f64> = days.iter().map(|d| card.unit.of(d) as f64).collect();
    let rolls: Vec<f64> = (0..days.len())
        .map(|i| {
            let a = i.saturating_sub(6);
            pts[a..=i].iter().sum::<f64>() / (i + 1 - a) as f64
        })
        .collect();
    let cum: Vec<f64> = pts
        .iter()
        .scan(0.0, |acc, v| {
            *acc += v;
            Some(*acc)
        })
        .collect();

    let max = (0..geo.cols.len())
        .map(|k| match geo.cols[k] {
            Column::Day(i) => pts[i].max(if layers.rolling { rolls[i] } else { 0.0 }),
            Column::Quiet { .. } => if layers.rolling { rolls[geo.last_day(k)] } else { 0.0 },
        })
        .fold(0.0, f64::max);
    let scale = Scale::new(max);
    let cscale = Scale::new(cum.last().copied().unwrap_or(0.0));
    let y = |v: f64| scale.y(v, H);
    let cy = |v: f64| cscale.y(v, H);
    let hover = hover.filter(|&k| k < geo.cols.len());

    let mut plot = el().key("daily/plot").w_full().h(H).child(columns::grid("daily", &scale, H));
    if let Some(k) = hover {
        plot = plot.child(columns::band("daily", &geo, H, k));
    }
    plot = plot.children(columns::quiet("daily", &geo, H, &dates));
    plot = plot.child(columns::bars("daily", &geo, H, &scale, &dates, &|i| vec![(pts[i], color)]));
    if let Some(k) = hover {
        let total = if let Column::Day(i) = geo.cols[k] { pts[i] } else { 0.0 };
        plot = plot.child(columns::lit("daily", &geo, H, &scale, total, k));
    }

    let layer = |key: &str, shape: Shape| canvas(shape.view_box(VW, H)).key(format!("daily/{key}")).absolute(0.0, 0.0).w_full().h(H);
    if layers.rolling {
        let line = columns::smooth(&(0..geo.cols.len()).map(|k| [geo.center(k), y(rolls[geo.last_day(k)])]).collect::<Vec<_>>(), H);
        plot = plot.child(theme::glow(
            layer("rolling", Shape::new().stroke_path(&line, 2.0, LineCap::Round, Color::WHITE.alpha(0.9))),
            Color::WHITE.alpha(0.7),
            4.0,
        ));
    }
    if layers.running_total {
        let mut line = Path::new().move_to([geo.x[0] * VW, H]);
        for k in 0..geo.cols.len() {
            line = line.line_to([geo.center(k), cy(cum[geo.last_day(k)])]);
        }
        plot = plot.child(theme::glow(layer("cum", Shape::new().stroke_path(&line, 2.2, LineCap::Round, text_color)), color, 5.0));
        for (m, (k, label)) in milestones(card, &geo, &cum).into_iter().enumerate() {
            let at = cum[geo.last_day(k)];
            plot = plot.child(
                el().key(format!("daily/mark/{m}"))
                    .absolute_frac(geo.center(k) / VW, cy(at) / H)
                    .child(
                        el().absolute(-5.0, -5.0)
                            .size(10.0, 10.0)
                            .radius(5.0)
                            .fill(Color::WHITE)
                            .border(3.0, color)
                            .drop_shadow(0.0, 0.0, 14.0, color),
                    )
                    .child({
                        // Left of its dot, unless that would cross the axis.
                        let t = text(label).font(theme::MONO_XS).color(Color::WHITE).w(180.0).drop_shadow(0.0, 0.0, 8.0, Color::BLACK);
                        if geo.center(k) / VW < 0.15 { t.absolute(10.0, -22.0) } else { t.absolute(-190.0, -22.0).align(Align::End) }
                    }),
            );
        }
    }

    if let Some(p) = card.peak
        && let Some(k) = geo.of_day(p)
    {
        let fx = geo.center(k) / VW;
        let label = text(format!("peak · {}", card.unit.short(card.unit.of(&days[p]))))
            .key("daily/peak")
            .font(theme::MONO_XS)
            .color(Color::WHITE)
            .drop_shadow(0.0, 0.0, 8.0, color)
            .w(140.0);
        let top = (y(pts[p]) - 18.0).max(-16.0) / H;
        plot = plot.child(if fx > 0.8 {
            label.absolute_frac(fx, top).ml(-140.0).align(Align::End)
        } else {
            label.absolute_frac(fx, top).ml(-4.0)
        });
    }

    if let Some(k) = hover {
        plot = plot.child(tooltip(card, &geo, k));
    }
    plot = plot.child(columns::pointer("daily", &geo, H, card.set_hover));

    let mut chart = row()
        .key("daily/chart")
        .w_full()
        .gap(12.0)
        .mt(26.0)
        .child(columns::ticks("daily", &scale, H, theme::axis(), Align::End))
        .child(col().grow(1.0).child(plot).child(columns::x_axis("daily", &geo, &dates)));
    if layers.running_total {
        chart = chart.child(columns::ticks("daily/cum", &cscale, H, text_color, Align::Start));
    }
    col().key("daily").w_full().child(chart)
}

/// Running-total marks: over all time, the first day each milestone was
/// crossed (the four largest crossed); otherwise the window's total. Each is
/// a column index with its label. Totals only grow on active days, so every
/// mark sits on a day column.
fn milestones(card: &Series, geo: &Geometry, cum: &[f64]) -> Vec<(usize, String)> {
    let Some(last) = geo.cols.len().checked_sub(1) else { return Vec::new() };
    if card.range != Range::All {
        return vec![(last, card.unit.short(cum[geo.last_day(last)] as i64))];
    }
    let mut marks: Vec<(usize, String)> = card
        .unit
        .tiers()
        .iter()
        .filter_map(|(t, l)| {
            let i = cum.iter().position(|v| v >= t)?;
            Some((geo.of_day(i)?, format!("{l} · {}", format::short_date(&card.days[i].date))))
        })
        .collect();
    let skip = marks.len().saturating_sub(4);
    marks.drain(..skip);
    marks
}

/// A day's box, as TT1 kept it: the date, what the day came to, a project's
/// models, a reply's tokens, what it cost. Nothing else, so it stays clean.
fn tooltip(card: &Series, geo: &Geometry, k: usize) -> El {
    let w: f32 = if card.detail.is_some() { 220.0 } else { 196.0 };
    let tip = columns::tip("daily", w);
    let tip = match geo.cols[k] {
        Column::Quiet { first, days } => {
            let from = &card.days[first].date;
            let to = &card.days[first + days - 1].date;
            tip.child(text(format!("{} – {}", format::short_date(from), format::short_date(to))).font(theme::LABEL).color(theme::dim()))
                .child(text(format!("{days} quiet days")).font(theme::SMALL_STAT).color(theme::bright()).mt(5.0).mb(9.0))
                .child(text(card.unit.none()).font(theme::LABEL).color(theme::soft()))
        }
        Column::Day(i) => {
            let d = &card.days[i];
            let tip = tip.child(text(format::day_label(&d.date)).font(theme::LABEL).color(theme::dim()));
            let n = card.unit.of(d);
            if n <= 0 {
                return columns::place(tip.child(text(card.unit.none()).font(theme::SMALL_STAT).color(theme::bright()).mt(5.0)), geo, k, w);
            }
            let mut lines = col().gap(5.0);
            if let Some(detail) = card.detail {
                lines = lines.child(detail(i).mb(4.0));
            }
            let line = |label: &str, value: String| {
                row()
                    .key(format!("daily/tip/{label}"))
                    .justify_between()
                    .gap(14.0)
                    .child(text(label.to_string()).font(theme::LABEL).color(theme::soft()))
                    .child(text(value).font(theme::MONO_SM).color(theme::text()))
            };
            if card.unit == Unit::Replies {
                lines = lines.child(line("tokens", format::tokens(d.tokens)));
            }
            lines = lines.child(line("est. cost", format::cost(d.cost_usd)));
            tip.child(text(card.unit.exact(n)).font(theme::SMALL_STAT).color(theme::bright()).mt(5.0).mb(9.0))
                .child(lines)
        }
    };
    columns::place(tip, geo, k, w)
}
