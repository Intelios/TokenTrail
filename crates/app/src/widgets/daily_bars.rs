//! A model card's daily tokens, as TT1 drew them, in void colours: solid bars
//! in the model's colour on a spine from its first active day to its last,
//! every idle run of three days or more folded into one quiet column. Bars
//! rise in from the left when the card opens or its range changes, and a band
//! follows the pointer to an exact tooltip. Two layers stay off by default:
//! the running total (on its own right axis, with milestone marks) and the
//! 7-day average.

use std::f32::consts::{FRAC_PI_2, PI};

use rune::{Align, Color, Edge, El, LineCap, Path, Shape, Spring, Transition, canvas, col, el, row, text};
use tt_core::pages::Column;
use tt_core::pages::model_card::ModelCard;
use tt_core::pages::overview::Range;

use crate::format;
use crate::state::State;
use crate::theme;

const VW: f32 = 1000.0;
const H: f32 = 250.0;
const HOVER_SPRING: Spring = Spring::new(0.18, 0.0);
/// A folded run is a little wider than a day, so its label has room.
const QUIET_W: f32 = 1.5;
/// TT1's columns: bars fill 72 % of their slot, never wider than 40 pt.
const BAR_FILL: f32 = 0.72;
const BAR_MAX: f32 = 40.0;
/// The rise: 8 ms a bar, the whole sweep never longer than this.
const SWEEP: f32 = 0.45;

/// The smallest of these steps whose three ticks clear `max` with a margin.
fn nice_step(max: f64, steps: &[f64], margin: f64) -> f64 {
    let max = max.max(1.0);
    let mag = 10f64.powf(max.log10().floor());
    steps.iter().map(|s| s * mag).find(|s| s * 3.0 >= max * margin).unwrap_or(mag * 10.0)
}

pub struct Layers {
    pub running_total: bool,
    pub rolling: bool,
}

/// Where each column sits, as fractions of the plot's width.
struct Geometry {
    cols: Vec<Column>,
    x: Vec<f32>,
    w: Vec<f32>,
}

impl Geometry {
    fn new(cols: Vec<Column>) -> Geometry {
        let weight = |c: &Column| if matches!(c, Column::Quiet { .. }) { QUIET_W } else { 1.0 };
        let total: f32 = cols.iter().map(weight).sum::<f32>().max(1.0);
        let mut x = Vec::with_capacity(cols.len());
        let mut w = Vec::with_capacity(cols.len());
        let mut at = 0.0;
        for c in &cols {
            x.push(at / total);
            w.push(weight(c) / total);
            at += weight(c);
        }
        Geometry { cols, x, w }
    }

    fn center(&self, k: usize) -> f32 {
        (self.x[k] + self.w[k] / 2.0) * VW
    }

    /// The last calendar day a column stands for.
    fn last_day(&self, k: usize) -> usize {
        match self.cols[k] {
            Column::Day(i) => i,
            Column::Quiet { first, days } => first + days - 1,
        }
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
    let total = cum.last().copied().unwrap_or(0.0);

    let max = geo
        .cols
        .iter()
        .enumerate()
        .map(|(k, c)| match c {
            Column::Day(i) => pts[*i].max(if layers.rolling { rolls[*i] } else { 0.0 }),
            Column::Quiet { .. } => if layers.rolling { rolls[geo.last_day(k)] } else { 0.0 },
        })
        .fold(0.0, f64::max);
    let step = nice_step(max, &[0.1, 0.2, 0.25, 0.5, 0.75, 1.0, 2.0, 2.5, 5.0, 7.5, 10.0], 1.08);
    let top = step * 3.0;
    let y = |v: f64| H - (v / top) as f32 * H;
    let cstep = nice_step(total, &[0.1, 0.125, 0.15, 0.2, 0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 2.5, 5.0, 7.5, 10.0], 1.04);
    let ctop = cstep * 3.0;
    let cy = |v: f64| H - (v / ctop) as f32 * H;
    let peak = card.peak;
    let hover = hover.filter(|&k| k < geo.cols.len());

    let mut plot = el().key("daily/plot").w_full().h(H);
    for k in 0..3 {
        plot = plot.child(
            el().key(format!("daily/grid/{k}"))
                .absolute(0.0, k as f32 * H / 3.0)
                .w_full()
                .h(1.0)
                .linear_gradient(
                    PI / 2.0,
                    [(0.0, Color::TRANSPARENT), (0.1, Color::WHITE.alpha(0.06)), (0.9, Color::WHITE.alpha(0.06)), (1.0, Color::TRANSPARENT)],
                ),
        );
    }

    // The hover band glides from column to column behind the bars.
    if let Some(k) = hover {
        plot = plot.child(
            el().key("daily/band")
                .absolute_frac(geo.x[k], 0.0)
                .w_frac(geo.w[k])
                .h(H)
                .radius(6.0)
                .linear_gradient(PI, [(0.0, Color::WHITE.alpha(0.0)), (0.35, Color::WHITE.alpha(0.05)), (1.0, Color::WHITE.alpha(0.07))])
                .motion(HOVER_SPRING),
        );
    }

    // Quiet runs: a faint band with the run's length standing up in it.
    for (k, c) in geo.cols.iter().enumerate() {
        if let Column::Quiet { first, days: n } = *c {
            plot = plot.child(
                col()
                    .key(format!("daily/quiet/{}", days[first].date))
                    .absolute_frac(geo.x[k], 0.0)
                    .w_frac(geo.w[k])
                    .h(H)
                    .center()
                    .radius(4.0)
                    .linear_gradient(PI, [(0.0, Color::WHITE.alpha(0.0)), (0.55, Color::WHITE.alpha(0.012)), (1.0, Color::WHITE.alpha(0.03))])
                    .child(
                        text(format!("{n} quiet {}", if n == 1 { "day" } else { "days" }))
                            .font(theme::MONO_XXS)
                            .color(theme::axis())
                            .w(110.0)
                            .align(Align::Center)
                            .rotate(-FRAC_PI_2),
                    ),
            );
        }
    }

    // One slot per day column, its bar centred in it and rising from the
    // baseline. The layer clips at the baseline, so a bar entering from below
    // grows up out of it, left to right.
    let spread = (geo.cols.len() as f32 * 0.008).min(SWEEP);
    let mut bars = el().key("daily/bars").absolute(0.0, 0.0).w_full().h(H).clip_y();
    for (k, c) in geo.cols.iter().enumerate() {
        let Column::Day(i) = *c else { continue };
        let v = pts[i];
        if v <= 0.0 {
            continue;
        }
        let h = (H - y(v)).max(2.0);
        let lit = hover == Some(k);
        let crown = if Some(i) == peak { Color::WHITE } else { color.mix(Color::WHITE, if lit { 0.45 } else { 0.16 }) };
        let body = if lit { color.mix(Color::WHITE, 0.2) } else { color };
        let r = 3.0;
        bars = bars.child(
            col()
                .key(format!("daily/slot/{}", days[i].date))
                .absolute_frac(geo.x[k], 0.0)
                .w_frac(geo.w[k])
                .h(H)
                .justify_end()
                .items_center()
                .child(
                    el().key(format!("daily/bar/{}", days[i].date))
                        .w_frac(BAR_FILL)
                        .max_w(BAR_MAX)
                        .min_w(1.0)
                        .h(h)
                        .corners([r, r, 0.0, 0.0])
                        .linear_gradient(PI, [(0.0, crown), (0.3, body), (1.0, body.alpha(0.8))])
                        .transition(Transition::move_edge(Edge::Bottom))
                        .enter_delay(spread * k as f32 / geo.cols.len() as f32),
                ),
        );
    }
    plot = plot.child(theme::glow(bars, color.alpha(0.4), 8.0));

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
        plot = plot.child(theme::glow(
            layer("cum", Shape::new().stroke_path(&line, 2.2, LineCap::Round, text_color)),
            color,
            5.0,
        ));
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

    if let Some(p) = peak
        && let Some(k) = geo.cols.iter().position(|c| *c == Column::Day(p))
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

    let x = geo.x.clone();
    let n = geo.cols.len();
    plot = plot.child(
        el().key("daily/hover")
            .absolute(0.0, 0.0)
            .w_full()
            .h(H)
            .on_pointer_move_local(move |s: &mut State, e, _tx| {
                if e.w <= 0.0 {
                    return;
                }
                let f = (e.x / e.w).clamp(0.0, 0.9999);
                let k = x.partition_point(|&x| x <= f).saturating_sub(1).min(n - 1);
                if let Some(card) = s.models.card.as_mut()
                    && card.hover != Some(k)
                {
                    card.hover = Some(k);
                }
            })
            .on_hover_change(|s: &mut State, inside, _tx| {
                if !inside && let Some(card) = s.models.card.as_mut() {
                    card.hover = None;
                }
            }),
    );

    let ticks = |labels: [String; 4], color: Color, align: Align| {
        col().w(if align == Align::End { 40.0 } else { 44.0 }).h(H).justify_between().mt(-5.0).children(
            labels.into_iter().map(move |l| text(l).font(theme::MONO_XS).color(color).align(align).w_full()),
        )
    };
    let label = |v: f64| if v == 0.0 { "0".to_string() } else { format::tokens(v.round() as i64) };
    let mut chart = row()
        .key("daily/chart")
        .w_full()
        .gap(12.0)
        .mt(26.0)
        .child(ticks([label(step * 3.0), label(step * 2.0), label(step), "0".into()], theme::axis(), Align::End))
        .child(col().grow(1.0).child(plot));
    if layers.running_total {
        chart = chart.child(ticks([label(ctop), label(cstep * 2.0), label(cstep), "0".into()], text_color, Align::Start));
    }
    col()
        .key("daily")
        .w_full()
        .child(chart)
        .child(x_axis(card, &geo, layers.running_total))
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
            let k = geo.cols.iter().position(|c| *c == Column::Day(i))?;
            Some((k, format!("{l} · {}", format::short_date(&card.days[i].date))))
        })
        .collect();
    let skip = marks.len().saturating_sub(4);
    marks.drain(..skip);
    marks
}

/// Dates under the day columns: a dozen at most, evenly spread, as months
/// once the spine runs past four months. Quiet columns carry their own label.
fn x_axis(card: &ModelCard, geo: &Geometry, right_axis: bool) -> El {
    let mut axis = el().key("daily/x").h(14.0).mt(10.0).ml(52.0).mr(if right_axis { 56.0 } else { 0.0 });
    let day_cols: Vec<(usize, usize)> =
        geo.cols.iter().enumerate().filter_map(|(k, c)| if let Column::Day(i) = c { Some((k, *i)) } else { None }).collect();
    let (Some(&(_, first)), Some(&(_, last))) = (day_cols.first(), day_cols.last()) else { return axis };
    let span = last - first;
    let mut ticks: Vec<(usize, String)> = Vec::new();
    if span > 120 {
        let mut seen: Option<&str> = None;
        for &(k, i) in &day_cols {
            let month = &card.days[i].date[..7];
            if seen != Some(month) {
                if seen.is_some() {
                    let d = &card.days[i].date;
                    let label = if &d[5..7] == "01" { d[..4].to_string() } else { format::month(d).to_string() };
                    ticks.push((k, label));
                }
                seen = Some(month);
            }
        }
        let every = ticks.len().div_ceil(12).max(1);
        ticks = ticks.into_iter().enumerate().filter(|(n, _)| n % every == 0).map(|(_, t)| t).collect();
    } else {
        let every = day_cols.len().div_ceil(10).max(1);
        ticks = day_cols.iter().step_by(every).map(|&(k, i)| (k, format::short_date(&card.days[i].date))).collect();
    }
    for (n, (k, label)) in ticks.into_iter().enumerate() {
        axis = axis.child(
            text(label)
                .key(format!("daily/x/{n}"))
                .font(theme::MONO_XS)
                .color(theme::axis())
                .absolute_frac(geo.center(k) / VW, 0.0)
                .w(60.0)
                .ml(-30.0)
                .align(Align::Center),
        );
    }
    axis
}

fn tooltip(card: &ModelCard, geo: &Geometry, k: usize, rolls: &[f64], cum: &[f64], text_color: Color) -> El {
    let fx = geo.center(k) / VW;
    let line = |label: &str, value: String, color: Color| {
        row()
            .key(format!("daily/tip/{label}"))
            .justify_between()
            .gap(14.0)
            .child(text(label.to_string()).font(theme::LABEL).color(theme::soft()))
            .child(text(value).font(theme::MONO_SM).color(color))
    };
    let tip = col()
        .key("daily/tip")
        .min_w(178.0)
        .px(14.0)
        .py(12.0)
        .radius(14.0)
        .fill(Color::srgba(0x0e0e0ed1))
        .backdrop_blur(14.0)
        .drop_shadow(0.0, 0.0, 44.0, Color::BLACK.alpha(0.9))
        .motion(HOVER_SPRING);
    let tip = match geo.cols[k] {
        Column::Quiet { first, days } => {
            let from = &card.days[first].date;
            let to = &card.days[first + days - 1].date;
            tip.child(text(format!("{} – {}", format::short_date(from), format::short_date(to))).font(theme::LABEL).color(theme::dim()))
                .child(text(format!("{days} quiet days")).font(theme::SMALL_STAT).color(theme::bright()).mt(5.0).mb(9.0))
                .child(line("no usage", String::new(), theme::text()))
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
    if fx > 0.55 { tip.absolute_frac(fx, 0.0).ml(-178.0 - 16.0) } else { tip.absolute_frac(fx, 0.0).ml(16.0) }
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
