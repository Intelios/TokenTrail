//! A model card's daily tokens: gradient bars in the model's colour, the
//! peak's top in white, with two layers off by default (the running total on
//! its own right axis, with milestone marks, and the 7-day average). Hovering
//! a day opens a frosted tooltip.

use std::f32::consts::PI;

use rune::{Align, Color, El, LineCap, Path, Shape, ShapeGradient, Spring, canvas, col, el, row, text};
use tt_core::pages::model_card::ModelCard;
use tt_core::pages::overview::Range;

use crate::format;
use crate::state::State;
use crate::theme;

const VW: f32 = 1000.0;
const H: f32 = 250.0;
const HOVER_SPRING: Spring = Spring::new(0.18, 0.0);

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

pub fn view(card: &ModelCard, color: Color, text_color: Color, layers: Layers, hover: Option<usize>) -> El {
    let days = &card.days;
    let n = days.len().max(1);
    let pts: Vec<f64> = days.iter().map(|d| d.tokens as f64).collect();
    let rolls: Vec<f64> = (0..days.len())
        .map(|i| {
            let a = i.saturating_sub(6);
            pts[a..=i].iter().sum::<f64>() / (i + 1 - a) as f64
        })
        .collect();
    let mut cum = Vec::with_capacity(days.len());
    let mut acc = 0.0;
    for v in &pts {
        acc += v;
        cum.push(acc);
    }
    let total = acc;

    let max = pts.iter().chain(if layers.rolling { rolls.iter() } else { [].iter() }).copied().fold(0.0, f64::max);
    let step = nice_step(max, &[0.1, 0.2, 0.25, 0.5, 0.75, 1.0, 2.0, 2.5, 5.0, 7.5, 10.0], 1.08);
    let top = step * 3.0;
    let y = |v: f64| H - (v / top) as f32 * H;
    let cstep = nice_step(total, &[0.1, 0.125, 0.15, 0.2, 0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 2.5, 5.0, 7.5, 10.0], 1.04);
    let ctop = cstep * 3.0;
    let cy = |v: f64| H - (v / ctop) as f32 * H;
    let slot = VW / n as f32;
    let xc = |i: usize| (i as f32 + 0.5) * slot;
    let peak = card.peak;

    // Every bar in one shape: a rect rounded on top, its gradient running from
    // full colour (white on the peak day) through 67 % at 55 % down to a trace.
    let gap = slot * if n > 60 { 0.22 } else if n > 20 { 0.12 } else { 0.09 };
    let mut bars = Shape::new();
    for (i, v) in pts.iter().enumerate() {
        let x0 = i as f32 * slot + gap / 2.0;
        let w = (slot - gap).max(0.6);
        let yt = y(*v).min(H - 2.0);
        let lit = hover == Some(i);
        let top = if Some(i) == peak { Color::WHITE } else if lit { color.mix(Color::WHITE, 0.35) } else { color };
        let gradient = ShapeGradient::linear(
            [x0, yt],
            [x0, H],
            [(0.0, top), (0.55, color.alpha(if lit { 0.85 } else { 0.67 })), (1.0, color.alpha(0.07))],
        );
        let r = (w / 2.0).min(3.0);
        bars = bars.rounded_rect_corners_gradient([x0, yt, w, H - yt], [r, r, r.min(1.0), r.min(1.0)], gradient);
    }
    let layer = |key: &str, shape: Shape| canvas(shape.view_box(VW, H)).key(format!("daily/{key}")).absolute(0.0, 0.0).w_full().h(H);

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
    plot = plot.child(theme::glow(layer("bars", bars), color.alpha(0.45), 8.0));

    if layers.rolling && !rolls.is_empty() {
        let line = smooth(&rolls.iter().enumerate().map(|(i, v)| [xc(i), y(*v)]).collect::<Vec<_>>());
        plot = plot.child(theme::glow(
            layer("rolling", Shape::new().stroke_path(&line, 2.0, LineCap::Round, Color::WHITE.alpha(0.9))),
            Color::WHITE.alpha(0.7),
            4.0,
        ));
    }
    if layers.running_total && !cum.is_empty() {
        let mut line = Path::new().move_to([xc(0), H]);
        for (i, v) in cum.iter().enumerate() {
            line = line.line_to([xc(i), cy(*v)]);
        }
        plot = plot.child(theme::glow(
            layer("cum", Shape::new().stroke_path(&line, 2.2, LineCap::Round, text_color)),
            color,
            5.0,
        ));
        for (k, (i, label)) in milestones(card, &cum).into_iter().enumerate() {
            plot = plot.child(
                el().key(format!("daily/mark/{k}"))
                    .absolute_frac(xc(i) / VW, cy(cum[i]) / H)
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
                        if xc(i) / VW < 0.15 { t.absolute(10.0, -22.0) } else { t.absolute(-190.0, -22.0).align(Align::End) }
                    }),
            );
        }
    }

    if let Some(p) = peak.filter(|&p| p < days.len()) {
        let fx = xc(p) / VW;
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

    if let Some(i) = hover.filter(|&i| i < days.len()) {
        plot = plot.child(tooltip(card, i, xc(i) / VW, &rolls, &cum, text_color));
    }

    plot = plot.child(
        el().key("daily/hover")
            .absolute(0.0, 0.0)
            .w_full()
            .h(H)
            .on_pointer_move_local(move |s: &mut State, e, _tx| {
                if e.w <= 0.0 {
                    return;
                }
                let i = ((e.x / e.w).clamp(0.0, 0.9999) * n as f32) as usize;
                if let Some(card) = s.models.card.as_mut()
                    && card.hover != Some(i)
                {
                    card.hover = Some(i);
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
        .child(x_axis(card, layers.running_total))
}

/// Running-total marks: over all time, the first day each milestone was
/// crossed (the four largest crossed); otherwise the window's total.
fn milestones(card: &ModelCard, cum: &[f64]) -> Vec<(usize, String)> {
    let Some(last) = cum.len().checked_sub(1) else { return Vec::new() };
    if card.range != Range::All {
        return vec![(last, format::tokens(cum[last] as i64))];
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
        .filter_map(|(t, l)| cum.iter().position(|v| v >= t).map(|i| (i, format!("{l} · {}", format::short_date(&card.days[i].date)))))
        .collect();
    let skip = marks.len().saturating_sub(4);
    marks.drain(..skip);
    marks
}

fn x_axis(card: &ModelCard, right_axis: bool) -> El {
    let n = card.days.len();
    let mut axis = el().key("daily/x").h(14.0).mt(10.0).ml(52.0).mr(if right_axis { 56.0 } else { 0.0 });
    if n == 0 {
        return axis;
    }
    let mut ticks: Vec<(f32, String)> = Vec::new();
    if n > 31 {
        let mut last_year = None;
        for (i, d) in card.days.iter().enumerate() {
            if d.date.ends_with("-01") {
                let year = &d.date[..4];
                let label = if n > 400 && last_year != Some(year) && d.date[5..7] == *"01" {
                    year.to_string()
                } else {
                    format::month(&d.date).to_string()
                };
                last_year = Some(year);
                ticks.push((i as f32 / n as f32, label));
            }
        }
        // Over long spans, keep about a dozen months.
        let every = ticks.len().div_ceil(12).max(1);
        ticks = ticks.into_iter().enumerate().filter(|(k, _)| k % every == 0).map(|(_, t)| t).collect();
    } else {
        let stride = if n > 10 { 7 } else { 1 };
        for i in (0..n).step_by(stride) {
            ticks.push(((i as f32 + 0.5) / n as f32, format::short_date(&card.days[i].date)));
        }
    }
    for (k, (fx, label)) in ticks.into_iter().enumerate() {
        axis = axis.child(
            text(label)
                .key(format!("daily/x/{k}"))
                .font(theme::MONO_XS)
                .color(theme::axis())
                .absolute_frac(fx, 0.0)
                .w(60.0)
                .ml(-30.0)
                .align(Align::Center),
        );
    }
    axis
}

fn tooltip(card: &ModelCard, i: usize, fx: f32, rolls: &[f64], cum: &[f64], text_color: Color) -> El {
    let d = &card.days[i];
    let avg = if card.active_days > 0 { card.tokens as f64 / card.active_days as f64 } else { 0.0 };
    let vs = if avg > 0.0 { (d.tokens as f64 / avg - 1.0) * 100.0 } else { 0.0 };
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
        .motion(HOVER_SPRING)
        .child(text(format::day_label(&d.date)).font(theme::LABEL).color(theme::dim()))
        .child(text(format!("{} tokens", format::tokens(d.tokens))).font(theme::SMALL_STAT).color(theme::bright()).mt(5.0).mb(9.0))
        .child(
            col()
                .gap(5.0)
                .child(line(
                    "vs average",
                    format!("{}{:.0}%", if vs >= 0.0 { "+" } else { "−" }, vs.abs()),
                    if vs >= 0.0 { theme::gain() } else { Color::srgb(0xffa3b4) },
                ))
                .child(line("running total", format::tokens(cum[i] as i64), text_color))
                .child(line("7-day average", format::tokens(rolls[i].round() as i64), theme::text()))
                .child(line("calls", format::grouped(d.calls), theme::text()))
                .child(line("est. cost", format::cost(d.cost_usd), theme::text())),
        );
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
