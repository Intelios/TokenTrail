//! A family card's daily tokens: the mockup's gradient bars, with optional
//! handover markers, a running total on its own axis and a 7-day average.
//! Unlike the other cards' columns, every calendar day keeps its own place on
//! the axis.

use std::f32::consts::PI;

use rune::{Align, Anim, Color, Edge, El, LineCap, Shape, Transition, canvas, col, el, row, text};
use tt_core::pages::family::{FamilyDay, Handover};
use tt_core::pages::family_card::FamilyCard;

use crate::format;
use crate::motion;
use crate::state::State;
use crate::theme;
use crate::widgets::columns::{self, Geometry, Scale, VW};

const H: f32 = 250.0;

pub struct Layers {
    pub handovers: bool,
    pub running_total: bool,
    pub rolling: bool,
}

pub fn view(
    card: &FamilyCard,
    color: Color,
    text_color: Color,
    layers: Layers,
    hover: Option<usize>,
) -> El {
    let days = &card.days;
    if days.is_empty() {
        return col()
            .key("family-chart")
            .w_full()
            .h(H)
            .mt(26.0)
            .center()
            .child(
                text("no usage in this range")
                    .font(theme::LABEL)
                    .color(theme::dim()),
            );
    }
    let dates: Vec<String> = days.iter().map(|d| d.date.clone()).collect();
    let geo = Geometry::new((0..days.len()).map(tt_core::pages::Column::Day).collect());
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
    let max = pts
        .iter()
        .enumerate()
        .map(|(i, v)| v.max(if layers.rolling { rolls[i] } else { 0.0 }))
        .fold(0.0, f64::max);
    let scale = Scale::new(max);
    let cscale = Scale::new(cum.last().copied().unwrap_or(0.0));
    let y = |v: f64| scale.y(v, H);
    let cy = |v: f64| cscale.y(v, H);
    let hover = hover.filter(|&k| k < days.len());
    let peak = (0..days.len())
        .filter(|&i| days[i].tokens > 0)
        .max_by_key(|&i| (days[i].tokens, std::cmp::Reverse(i)));

    let mut plot = el()
        .key("family-chart/plot")
        .w_full()
        .h(H)
        .child(columns::grid("family-chart", &scale, H));
    if let Some(k) = hover {
        plot = plot.child(columns::band("family-chart", &geo, H, k));
    }
    plot = plot.child(bars(days, &geo, H, &scale, peak, color, text_color));
    if layers.rolling {
        let line = columns::smooth(
            &(0..days.len())
                .map(|i| [geo.center(i), y(rolls[i])])
                .collect::<Vec<_>>(),
            H,
        );
        plot = plot.child(theme::glow(
            layer(
                "rolling",
                Shape::new().stroke_path(&line, 2.0, LineCap::Round, Color::WHITE.alpha(0.9)),
            ),
            Color::WHITE.alpha(0.7),
            4.0,
        ));
    }
    if layers.running_total {
        let line = columns::smooth(
            &(0..days.len())
                .map(|i| [geo.center(i), cy(cum[i])])
                .collect::<Vec<_>>(),
            H,
        );
        plot = plot.child(theme::glow(
            layer(
                "cum",
                Shape::new().stroke_path(&line, 2.2, LineCap::Round, text_color),
            ),
            color,
            5.0,
        ));
    }
    if layers.handovers {
        plot = plot.children(handover_marks(&card.handovers, days, &geo, color));
    }
    if let Some(k) = hover {
        plot = plot.child(tooltip(&days[k], &geo, k));
    }
    plot = plot.child(columns::pointer("family-chart", &geo, H, set_hover));

    let mut chart = row()
        .key("family-chart/chart")
        .w_full()
        .gap(12.0)
        .mt(32.0)
        .child(columns::ticks(
            "family-chart",
            &scale,
            H,
            theme::axis(),
            Align::End,
        ))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(plot)
                .child(columns::x_axis("family-chart", &geo, &dates)),
        );
    if layers.running_total {
        chart = chart.child(columns::ticks(
            "family-chart/cum",
            &cscale,
            H,
            text_color,
            Align::Start,
        ));
    }
    col().key("family-chart").w_full().child(chart)
}

fn layer(key: &str, shape: Shape) -> El {
    canvas(shape.view_box(VW, H))
        .key(format!("family-chart/{key}"))
        .absolute(0.0, 0.0)
        .w_full()
        .h(H)
}

fn bars(
    days: &[FamilyDay],
    geo: &Geometry,
    h: f32,
    scale: &Scale,
    peak: Option<usize>,
    color: Color,
    text_color: Color,
) -> El {
    let bars: Vec<El> = days
        .iter()
        .enumerate()
        .filter(|(_, d)| d.tokens > 0)
        .map(|(i, d)| {
            let bar_h = (h - scale.y(d.tokens as f64, h)).max(2.0);
            let top = if Some(i) == peak {
                Color::WHITE
            } else {
                text_color
            };
            let bottom = color.alpha(0.08);
            el().key(format!("family-chart/bar/{}", d.date))
                .absolute_frac(geo.x[i] + geo.w[i] * 0.1, ((h - bar_h) / h).max(0.0))
                .w_frac(geo.w[i] * 0.8)
                .h(bar_h)
                .radius(2.0)
                .linear_gradient(
                    PI / 2.0,
                    [(0.0, top), (0.55, color.alpha(0.72)), (1.0, bottom)],
                )
                .drop_shadow(0.0, -2.0, 10.0, color.alpha(0.35))
                .transition(Transition::move_edge(Edge::Bottom))
                .transition_motion(motion::GROW, Anim::INSTANT)
                .enter_delay((i as f32 * 0.008).min(motion::GROW_SPREAD))
        })
        .collect();
    el().key("family-chart/bars")
        .absolute(0.0, 0.0)
        .w_full()
        .h(h)
        .clip_y()
        .children(bars)
}

fn handover_marks(
    handovers: &[Handover],
    days: &[FamilyDay],
    geo: &Geometry,
    color: Color,
) -> Vec<El> {
    let mut marks = Vec::new();
    let mut last_label = -10.0_f32;
    let mut lane = 0;
    for h in handovers {
        let Some(i) = days.iter().position(|d| d.date == h.date) else {
            continue;
        };
        let fx = geo.center(i) / VW;
        let mut mark = el()
            .key(format!("family-chart/handover/{}", h.date))
            .absolute_frac(fx, 0.0)
            .w(1.0)
            .h(H)
            .linear_gradient(
                PI,
                [
                    (0.0, Color::WHITE.alpha(0.42)),
                    (0.7, Color::WHITE.alpha(0.08)),
                    (1.0, Color::TRANSPARENT),
                ],
            );
        if (fx - last_label).abs() > 0.09 {
            lane = 1 - lane;
            let label = row()
                .gap(6.0)
                .child(
                    text(format!("→ {}", short_model(&h.model)))
                        .font(theme::MONO_XS)
                        .color(Color::WHITE),
                )
                .child(
                    text(format::short_date(&h.date))
                        .font(theme::MONO_XS)
                        .color(theme::dim()),
                )
                .drop_shadow(0.0, 0.0, 8.0, Color::BLACK);
            let at = if fx > 0.78 {
                label
                    .absolute(-150.0, 4.0 + lane as f32 * 14.0)
                    .w(150.0)
                    .justify_end()
            } else {
                label.absolute(6.0, 4.0 + lane as f32 * 14.0)
            };
            mark = mark.child(at);
            last_label = fx;
        }
        mark = mark.child(
            el().absolute(-3.5, -4.0)
                .size(8.0, 8.0)
                .fill(Color::WHITE)
                .radius(1.0)
                .rotate(0.785)
                .drop_shadow(0.0, 0.0, 8.0, color),
        );
        marks.push(mark);
    }
    marks
}

fn tooltip(day: &FamilyDay, geo: &Geometry, k: usize) -> El {
    let w = 224.0;
    let tip = columns::tip("family-chart", w).child(
        text(format::day_label(&day.date))
            .font(theme::LABEL)
            .color(theme::dim()),
    );
    if day.tokens <= 0 {
        return columns::place(
            tip.child(
                text("no usage")
                    .font(theme::SMALL_STAT)
                    .color(theme::bright())
                    .mt(5.0),
            ),
            geo,
            k,
            w,
        );
    }
    let mut lines = col().gap(5.0);
    for m in day.models.iter().take(4) {
        lines = lines.child(
            row()
                .justify_between()
                .gap(14.0)
                .child(
                    text(short_model(&m.model))
                        .font(theme::LABEL)
                        .color(theme::soft()),
                )
                .child(
                    text(format::tokens(m.tokens))
                        .font(theme::MONO_SM)
                        .color(theme::bright()),
                ),
        );
    }
    if day.models.len() > 4 {
        let rest: i64 = day.models.iter().skip(4).map(|m| m.tokens).sum();
        lines = lines.child(
            row()
                .justify_between()
                .gap(14.0)
                .child(
                    text(format!("{} more", day.models.len() - 4))
                        .font(theme::LABEL)
                        .color(theme::dim()),
                )
                .child(
                    text(format::tokens(rest))
                        .font(theme::MONO_SM)
                        .color(theme::soft()),
                ),
        );
    }
    let tip = tip
        .child(
            text(format!("{} tokens", format::tokens(day.tokens)))
                .font(theme::SMALL_STAT)
                .color(theme::bright())
                .mt(5.0)
                .mb(10.0),
        )
        .child(lines);
    let tip = if day.cost_usd.is_some() {
        tip.child(
            row()
                .justify_between()
                .mt(10.0)
                .child(text("est. cost").font(theme::LABEL).color(theme::dim()))
                .child(
                    text(format::cost(day.cost_usd))
                        .font(theme::MONO_SM)
                        .color(theme::soft()),
                ),
        )
    } else {
        tip
    };
    columns::place(tip, geo, k, w)
}

fn short_model(model: &str) -> String {
    model
        .strip_prefix("claude-")
        .or_else(|| model.strip_prefix("gpt-"))
        .unwrap_or(model)
        .to_string()
}

fn set_hover(s: &mut State, k: Option<usize>) {
    if let Some(card) = s.families.card.as_mut()
        && card.hover != k
    {
        card.hover = k;
    }
}

fn buckets(days: &[tt_core::pages::family::FamilyModelDay]) -> Vec<i64> {
    if days.is_empty() {
        return Vec::new();
    }
    let n = days.len().min(60);
    let mut out = vec![0i64; n];
    for (i, d) in days.iter().enumerate() {
        let b = i * n / days.len();
        out[b] += d.tokens;
    }
    out
}

pub fn strip_max(model: &tt_core::pages::family::FamilyModel) -> f32 {
    buckets(&model.days).into_iter().max().unwrap_or(0) as f32
}

/// A model's range as at most 60 time buckets. Intensity is relative to the
/// family's busiest bucket, so rows can be compared at a glance.
pub fn strip(model: &tt_core::pages::family::FamilyModel, max: f32, color: Color, key: &str) -> El {
    let vals = buckets(&model.days);
    let max = max.max(1.0);
    row()
        .key(key.to_string())
        .gap(0.8)
        .h(14.0)
        .items_center()
        .children(vals.into_iter().enumerate().map(|(i, v)| {
            let name = model.model.clone();
            let cell = el()
                .key(format!("{key}/cell/{i}"))
                .w(2.0)
                .h(10.0)
                .radius(1.0);
            let cell = if v > 0 {
                let a = 0.18 + 0.82 * (v as f32 / max).sqrt();
                cell.fill(color.alpha(a))
            } else {
                cell.fill(Color::WHITE.alpha(0.045))
            };
            cell.on_hover_change(move |s: &mut State, inside, _| {
                if inside {
                    s.families.strip_hover = Some((name.clone(), i));
                } else if s
                    .families
                    .strip_hover
                    .as_ref()
                    .is_some_and(|(m, k)| m == &name && *k == i)
                {
                    s.families.strip_hover = None;
                }
            })
        }))
}

/// The dates and total a strip cell stands for.
pub fn bucket_text(model: &tt_core::pages::family::FamilyModel, k: usize) -> Option<String> {
    let days = &model.days;
    if days.is_empty() {
        return None;
    }
    let n = days.len().min(60);
    let k = k.min(n - 1);
    let a = k * days.len() / n;
    let b = ((k + 1) * days.len() / n).saturating_sub(1).max(a);
    let tokens: i64 = buckets(days).get(k).copied().unwrap_or(0);
    let range = if a == b {
        crate::format::short_date(&days[a].date)
    } else {
        format!(
            "{} – {}",
            crate::format::short_date(&days[a].date),
            crate::format::short_date(&days[b].date)
        )
    };
    Some(format!(
        "{} · {} tokens",
        range,
        crate::format::tokens(tokens)
    ))
}
