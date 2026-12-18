//! A model card's daily tokens: TT1's columns in the model's colour
//! (`widgets/columns.rs`), with two layers off by default: the running total
//! (on its own right axis, with milestone marks) and the 7-day average.

use rune::{Align, Color, El, LineCap, Path, Shape, canvas, col, el, row, text};
use tt_core::pages::Column;
use tt_core::pages::model_card::ModelCard;
use tt_core::pages::overview::Range;

use crate::format;
use crate::state::State;
use crate::theme;
use crate::widgets::columns::{self, Geometry, Scale, VW};

const H: f32 = 250.0;

pub struct Layers {
    pub running_total: bool,
    pub rolling: bool,
}

fn set_hover(s: &mut State, k: Option<usize>) {
    if let Some(card) = s.models.card.as_mut()
        && card.hover != k
    {
        card.hover = k;
    }
}

pub fn view(card: &ModelCard, color: Color, text_color: Color, layers: Layers, hover: Option<usize>) -> El {
    let geo = Geometry::new(card.columns());
    let days = &card.days;
    if geo.cols.is_empty() {
        return col()
            .key("daily")
            .w_full()
            .h(H)
            .mt(26.0)
            .center()
            .child(text("no usage in this range").font(theme::LABEL).color(theme::dim()));
    }
    let dates: Vec<String> = days.iter().map(|d| d.date.clone()).collect();

    // The layers run over the calendar, idle days counted as the zeros they
    // are, and are read at each column's last day.
    let pts: Vec<f64> = days.iter().map(|d| d.tokens as f64).collect();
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
        let line = smooth(&(0..geo.cols.len()).map(|k| [geo.center(k), y(rolls[geo.last_day(k)])]).collect::<Vec<_>>());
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
        let label = text(format!("peak · {}", format::tokens(days[p].tokens)))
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
        plot = plot.child(tooltip(card, &geo, k, &rolls, &cum, text_color));
    }
    plot = plot.child(columns::pointer("daily", &geo, H, set_hover));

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
fn milestones(card: &ModelCard, geo: &Geometry, cum: &[f64]) -> Vec<(usize, String)> {
    let Some(last) = geo.cols.len().checked_sub(1) else { return Vec::new() };
    if card.range != Range::All {
        return vec![(last, format::tokens(cum[geo.last_day(last)] as i64))];
    }
    let tiers: [(f64, &str); 8] = [
        (1e8, "100m"),
        (5e8, "500m"),
        (1e9, "1b"),
        (2e9, "2b"),
        (5e9, "5b"),
        (1e10, "10b"),
        (2e10, "20b"),
        (5e10, "50b"),
    ];
    let mut marks: Vec<(usize, String)> = tiers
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

fn tooltip(card: &ModelCard, geo: &Geometry, k: usize, rolls: &[f64], cum: &[f64], text_color: Color) -> El {
    const W: f32 = 196.0;
    let line = |label: &str, value: String, color: Color| {
        row()
            .key(format!("daily/tip/{label}"))
            .justify_between()
            .gap(14.0)
            .child(text(label.to_string()).font(theme::LABEL).color(theme::soft()))
            .child(text(value).font(theme::MONO_SM).color(color))
    };
    let tip = columns::tip("daily", W);
    let tip = match geo.cols[k] {
        Column::Quiet { first, days } => {
            let from = &card.days[first].date;
            let to = &card.days[first + days - 1].date;
            tip.child(text(format!("{} – {}", format::short_date(from), format::short_date(to))).font(theme::LABEL).color(theme::dim()))
                .child(text(format!("{days} quiet days")).font(theme::SMALL_STAT).color(theme::bright()).mt(5.0).mb(9.0))
                .child(text("no usage").font(theme::LABEL).color(theme::soft()))
        }
        Column::Day(i) => {
            let d = &card.days[i];
            let avg = if card.active_days > 0 { card.tokens as f64 / card.active_days as f64 } else { 0.0 };
            let vs = if avg > 0.0 { (d.tokens as f64 / avg - 1.0) * 100.0 } else { 0.0 };
            let mut lines = col().gap(5.0);
            if d.tokens > 0 {
                lines = lines.child(line(
                    "vs average",
                    format!("{}{:.0}%", if vs >= 0.0 { "+" } else { "−" }, vs.abs()),
                    if vs >= 0.0 { theme::gain() } else { Color::srgb(0xffa3b4) },
                ));
            }
            lines = lines
                .child(line("running total", format::tokens_exact(cum[i] as i64), text_color))
                .child(line("7-day average", format::tokens_exact(rolls[i].round() as i64), theme::text()))
                .child(line("calls", format::grouped(d.calls), theme::text()))
                .child(line("est. cost", format::cost(d.cost_usd), theme::text()));
            let head = if d.tokens > 0 { format!("{} tokens", format::tokens_exact(d.tokens)) } else { "no usage".to_string() };
            tip.child(text(format::day_label(&d.date)).font(theme::LABEL).color(theme::dim()))
                .child(text(head).font(theme::SMALL_STAT).color(theme::bright()).mt(5.0).mb(9.0))
                .child(lines)
        }
    };
    columns::place(tip, geo, k, W)
}

/// A smooth line through `pts` (Catmull-Rom, as the mockup draws its average).
fn smooth(pts: &[[f32; 2]]) -> Path {
    let Some(first) = pts.first() else { return Path::new() };
    let mut path = Path::new().move_to(*first);
    if pts.len() == 1 {
        return path.line_to([first[0] + 0.01, first[1]]);
    }
    for i in 0..pts.len() - 1 {
        let p0 = pts[i.saturating_sub(1)];
        let (p1, p2) = (pts[i], pts[i + 1]);
        let p3 = pts[(i + 2).min(pts.len() - 1)];
        path = path.cubic_to(
            [p1[0] + (p2[0] - p0[0]) / 6.0, (p1[1] + (p2[1] - p0[1]) / 6.0).min(H)],
            [p2[0] - (p3[0] - p1[0]) / 6.0, (p2[1] - (p3[1] - p1[1]) / 6.0).min(H)],
            p2,
        );
    }
    path
}
