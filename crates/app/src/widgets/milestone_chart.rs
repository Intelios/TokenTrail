//! The milestone race: both models' cumulative measured tokens since each
//! one's first use, aligned at day zero. The default log view fits its floor
//! to the curves instead of reserving an empty basement for day-0 tiers both
//! models already blew past; a linear switch reveals raw volume disparity.
//!
//! Segments stay straight between measured days so every milestone crossing
//! dot sits at the exact intersection of its curve and its tier line. Dots
//! render as native circles so wide viewports never stretch them into ovals,
//! and end totals sit in a dedicated right gutter clear of the lines.

use std::collections::hash_map::DefaultHasher;
use std::f32::consts::PI;
use std::hash::{Hash, Hasher};

use rune::{
    Align, Color, El, LineCap, Path, Shape, ShapeGradient, StrokeStyle, canvas, col, el, row, text,
};
use tt_core::pages::compare::{MILESTONE_TIERS, MilestoneHit, Milestones, ModelGrowth};

use crate::format;
use crate::motion;
use crate::state::{MilestoneScale, State};
use crate::theme;
use crate::widgets::columns::{self, Scale, VW};

/// Lowest log10 floor when at least one model has reached 1M, so a single
/// tiny warmup call on day 0 never creates empty decades below 100K.
const FLOOR_MIN_LOG: f64 = 5.0;
/// Minimum vertical span in log10 decades so flat or 1-day histories read calm.
const MIN_LOG_SPAN: f64 = 0.8;
/// Right margin inside the chart column reserved for end-of-curve total labels.
const END_GUTTER: f32 = 58.0;
/// Approximate plot width in points for spacing and collision checks.
const PLOT_PT: f32 = 1000.0;

#[derive(Debug, Clone, Copy)]
enum YScale {
    Log { floor_log: f64, top_log: f64 },
    Linear(Scale),
}

struct Axes {
    max_day: i64,
    min_start: i64,
    scale: YScale,
}

impl Axes {
    fn of(m: &Milestones, kind: MilestoneScale) -> Axes {
        let max_day = m.first.days_since_first.max(m.second.days_since_first).max(1);
        let min_start = [&m.first, &m.second]
            .into_iter()
            .filter_map(|g| g.daily_cumulative.first().copied())
            .filter(|&v| v > 0)
            .min()
            .unwrap_or(1);
        let highest_total = m.first.total.max(m.second.total).max(1) as f64;
        let scale = match kind {
            MilestoneScale::Linear => YScale::Linear(Scale::new(highest_total)),
            MilestoneScale::Log => {
                let start_log = (min_start as f64).log10();
                let end_log = highest_total.log10();
                let raw_span = (end_log - start_log).max(0.0);
                let (bottom_pad, top_pad) = if raw_span < MIN_LOG_SPAN {
                    let extra = MIN_LOG_SPAN - raw_span;
                    (extra * 0.4 + 0.08, extra * 0.6 + 0.08)
                } else {
                    ((raw_span * 0.09).clamp(0.12, 0.25), (raw_span * 0.09).clamp(0.12, 0.22))
                };
                let mut floor_log = (start_log - bottom_pad).max(0.0);
                if highest_total >= 1_000_000.0 {
                    floor_log = floor_log.max(FLOOR_MIN_LOG);
                }
                let top_log = (end_log + top_pad).max(floor_log + MIN_LOG_SPAN);
                YScale::Log { floor_log, top_log }
            }
        };
        Axes { max_day, min_start, scale }
    }

    /// X of a day since first use, in `VW` units. Square-root scaling gives
    /// early milestone days room instead of spending the plot on a long tail.
    fn x(&self, day: i64) -> f32 {
        ((day.max(0) as f64 / self.max_day as f64).sqrt() * VW as f64) as f32
    }

    /// Y of a token count in a plot `h` tall, clamped into it.
    fn y(&self, tokens: f64, h: f32) -> f32 {
        match self.scale {
            YScale::Log { floor_log, top_log } => {
                let log = tokens.max(1.0).log10().clamp(floor_log, top_log);
                h - ((log - floor_log) / (top_log - floor_log)) as f32 * h
            }
            YScale::Linear(s) => s.y(tokens.max(0.0), h).clamp(0.0, h),
        }
    }

    /// Whether a value sits cleanly inside the plotted Y range (not clamped off).
    fn contains_y(&self, tokens: f64) -> bool {
        match self.scale {
            YScale::Log { floor_log, top_log } => {
                let log = tokens.max(1.0).log10();
                log >= floor_log && log <= top_log
            }
            YScale::Linear(s) => tokens >= 0.0 && tokens <= s.top,
        }
    }

    fn hash_into(&self, hasher: &mut DefaultHasher) {
        self.max_day.hash(hasher);
        match self.scale {
            YScale::Log { floor_log, top_log } => {
                0u8.hash(hasher);
                floor_log.to_bits().hash(hasher);
                top_log.to_bits().hash(hasher);
            }
            YScale::Linear(s) => {
                1u8.hash(hasher);
                s.top.to_bits().hash(hasher);
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Tick {
    value: f64,
    y: f32,
    is_tier: bool,
}

#[derive(Debug, Clone, Copy)]
struct Crossing {
    side: usize,
    tier: &'static str,
    days: i64,
    /// X in `VW` units.
    x: f32,
    /// Y in plot points.
    y: f32,
}

/// Lift dim brand tones (such as GLM stone or Meta blue) so lines and dots stay
/// luminous against OLED black without washing out bright maker colours.
fn stroke_color(c: Color) -> Color {
    if c.luminance() < 0.16 { c.mix(Color::WHITE, 0.28) } else { c }
}

fn same_color(a: Color, b: Color) -> bool {
    (a.r - b.r).abs() < 0.01 && (a.g - b.g).abs() < 0.01 && (a.b - b.b).abs() < 0.01
}

/// Milestone tiers every non-empty model already cleared on its very first day.
fn cleared_day0(m: &Milestones) -> Vec<&'static str> {
    let active: Vec<&ModelGrowth> =
        [&m.first, &m.second].into_iter().filter(|g| !g.daily_cumulative.is_empty()).collect();
    if active.is_empty() {
        return Vec::new();
    }
    MILESTONE_TIERS
        .iter()
        .filter(|&&(target, _)| active.iter().all(|g| g.daily_cumulative[0] >= target))
        .map(|&(_, tier)| tier)
        .collect()
}

/// Quiet caption explaining why early tiers have no crossing dots when every
/// model in the matchup already passed them on day 0.
pub fn day0_note(m: &Milestones) -> Option<String> {
    let cleared = cleared_day0(m);
    if cleared.is_empty() {
        return None;
    }
    let who = if !m.first.daily_cumulative.is_empty() && !m.second.daily_cumulative.is_empty() {
        "both passed"
    } else {
        "passed"
    };
    let tiers = match cleared.as_slice() {
        [a] => (*a).to_string(),
        [a, b] => format!("{a} & {b}"),
        [first, .., last] => format!("{first}–{last}"),
        [] => unreachable!(),
    };
    Some(format!("{who} {tiers} on day 0"))
}

fn y_ticks(axes: &Axes, h: f32) -> Vec<Tick> {
    match axes.scale {
        YScale::Linear(scale) => scale
            .levels()
            .into_iter()
            .filter(|&v| v > 0.0)
            .map(|v| {
                let is_tier = MILESTONE_TIERS
                    .iter()
                    .any(|&(t, _)| t > axes.min_start && (v - t as f64).abs() < 1.0);
                Tick { value: v, y: axes.y(v, h), is_tier }
            })
            .collect(),
        YScale::Log { floor_log, top_log } => {
            let mut ticks: Vec<Tick> = Vec::new();
            let mut try_add = |value: f64, is_tier: bool, min_gap: f32| {
                if !axes.contains_y(value) {
                    return;
                }
                let y = axes.y(value, h);
                if y < 10.0 || y > h - 10.0 {
                    return;
                }
                if ticks.iter().any(|t| (t.y - y).abs() < min_gap) {
                    return;
                }
                ticks.push(Tick { value, y, is_tier });
            };
            // Priority 1: active milestone tiers inside the curves' span.
            for &(target, _) in &MILESTONE_TIERS {
                if target > axes.min_start {
                    try_add(target as f64, true, 15.0);
                }
            }
            let min_p = floor_log.floor() as i32;
            let max_p = top_log.ceil() as i32;
            // Priority 2: powers of ten.
            for p in min_p..=max_p {
                try_add(10f64.powi(p), false, 20.0);
            }
            // Priority 3: 5×10^p when spacing allows.
            for p in min_p..=max_p {
                try_add(5.0 * 10f64.powi(p), false, 38.0);
            }
            // Priority 4: 2×10^p on zoomed ranges.
            for p in min_p..=max_p {
                try_add(2.0 * 10f64.powi(p), false, 42.0);
            }
            ticks.sort_by(|a, b| a.value.total_cmp(&b.value));
            ticks
        }
    }
}

fn curve_points(g: &ModelGrowth, axes: &Axes, h: f32) -> Vec<[f32; 2]> {
    g.daily_cumulative
        .iter()
        .enumerate()
        .map(|(i, &v)| [axes.x(i as i64), axes.y(v.max(1) as f64, h)])
        .collect()
}

/// Exact intersection of the straight polyline segment `(d-1 -> d)` with the
/// milestone tier's horizontal line. Day-0 overshoots return `None` so dots
/// never float in empty space below a curve's starting point.
fn crossing_point(g: &ModelGrowth, hit: &MilestoneHit, axes: &Axes, h: f32) -> Option<[f32; 2]> {
    if hit.days <= 0 {
        return None;
    }
    let d = hit.days as usize;
    if d >= g.daily_cumulative.len() {
        return None;
    }
    let prev = g.daily_cumulative[d - 1];
    let curr = g.daily_cumulative[d];
    if prev >= hit.target || curr < hit.target {
        return None;
    }
    if !axes.contains_y(hit.target as f64) {
        return None;
    }
    let y_target = axes.y(hit.target as f64, h);
    if matches!(axes.scale, YScale::Linear(_)) && h - y_target < 22.0 {
        return None;
    }
    let p0 = [axes.x(hit.days - 1), axes.y(prev.max(1) as f64, h)];
    let p1 = [axes.x(hit.days), axes.y(curr.max(1) as f64, h)];
    let dy = p0[1] - p1[1];
    let t = if dy.abs() > 1e-4 { ((p0[1] - y_target) / dy).clamp(0.0, 1.0) } else { 1.0 };
    Some([p0[0] + t * (p1[0] - p0[0]), y_target])
}

/// All visible milestone crossings across both sides, highest tiers taking
/// precedence if two crossings would otherwise crowd on a steep linear climb.
fn crossings(m: &Milestones, axes: &Axes, h: f32) -> Vec<Crossing> {
    let mut out = Vec::new();
    for (side, g) in [&m.first, &m.second].into_iter().enumerate() {
        let mut kept: Vec<Crossing> = Vec::new();
        for hit in g.hits.iter().rev() {
            let Some([x, y]) = crossing_point(g, hit, axes, h) else { continue };
            let crowded = kept.iter().any(|k| {
                let dx = (k.x - x) / VW * PLOT_PT;
                let dy = k.y - y;
                dx.hypot(dy) < 14.0
            });
            if !crowded {
                kept.push(Crossing { side, tier: hit.tier, days: hit.days, x, y });
            }
        }
        kept.reverse();
        out.extend(kept);
    }
    out
}

/// Interpolated screen Y of a curve at `x_vw`, if the curve spans that X.
fn curve_y_at(pts: &[[f32; 2]], x_vw: f32) -> Option<f32> {
    if pts.is_empty() {
        return None;
    }
    if x_vw < pts[0][0] - 0.5 || x_vw > pts.last()?[0] + 0.5 {
        return None;
    }
    if pts.len() == 1 {
        return Some(pts[0][1]);
    }
    for w in pts.windows(2) {
        if x_vw >= w[0][0] - 0.5 && x_vw <= w[1][0] + 0.5 {
            let dx = w[1][0] - w[0][0];
            let t = if dx.abs() > 1e-4 { ((x_vw - w[0][0]) / dx).clamp(0.0, 1.0) } else { 0.0 };
            return Some(w[0][1] + t * (w[1][1] - w[0][1]));
        }
    }
    None
}

fn path_of(pts: &[[f32; 2]]) -> Path {
    let Some(first) = pts.first() else { return Path::new() };
    let mut path = Path::new().move_to(*first);
    if pts.len() == 1 {
        // A model seen on one day still leaves a short mark.
        return path.line_to([first[0] + VW / 160.0, first[1]]);
    }
    for p in &pts[1..] {
        path = path.line_to(*p);
    }
    path
}

fn area_of(pts: &[[f32; 2]], h: f32) -> Option<Path> {
    if pts.len() < 2 {
        return None;
    }
    let first = pts[0];
    let last = *pts.last()?;
    let mut path = Path::new().move_to([first[0], h]).line_to(first);
    for p in &pts[1..] {
        path = path.line_to(*p);
    }
    Some(path.line_to([last[0], h]).close())
}

fn curves(m: &Milestones, axes: &Axes, strokes: [Color; 2], same_family: bool, h: f32) -> Vec<El> {
    let mut version = DefaultHasher::new();
    h.to_bits().hash(&mut version);
    same_family.hash(&mut version);
    axes.hash_into(&mut version);
    for g in [&m.first, &m.second] {
        g.daily_cumulative.hash(&mut version);
    }
    for c in strokes {
        [c.r, c.g, c.b, c.a].map(f32::to_bits).hash(&mut version);
    }
    let sides: Vec<(Vec<[f32; 2]>, Color)> = [&m.first, &m.second]
        .into_iter()
        .enumerate()
        .map(|(i, g)| (curve_points(g, axes, h), strokes[i]))
        .collect();
    let layer = rune::memo("milestones/curves".to_string(), version.finish(), move || {
        let mut layer = el().key("milestones/curves").absolute(0.0, 0.0).w_full().h(h);
        let layer_of = |key: String, shape: Shape| {
            canvas(shape.view_box(VW, h)).key(key).absolute(0.0, 0.0).w_full().h(h)
        };
        // Translucent vertical washes first so neither stroke is ever veiled by
        // the other curve's fill. Same-family matchups wash only the solid side
        // so the shaded territory between the two curves reads immediately.
        for (side, (pts, color)) in sides.iter().enumerate() {
            if side == 1 && same_family {
                continue;
            }
            let Some(area) = area_of(pts, h) else { continue };
            let top_alpha = if side == 0 { 0.14 } else { 0.075 };
            let fill = Shape::new().fill_path_gradient(&area, ShapeGradient::vertical(color.alpha(top_alpha), color.alpha(0.0)));
            layer = layer.child(layer_of(format!("milestones/area/{side}"), fill));
        }
        // Dashed second curve underneath solid first curve.
        for side in [1usize, 0usize] {
            let (pts, color) = &sides[side];
            if pts.is_empty() {
                continue;
            }
            let path = path_of(pts);
            layer = layer.child(theme::glow(
                layer_of(
                    format!("milestones/curve/{side}/glow"),
                    Shape::new().stroke_path(&path, if side == 0 { 4.8 } else { 4.0 }, LineCap::Round, color.alpha(if side == 0 { 0.22 } else { 0.14 })),
                ),
                *color,
                7.0,
            ));
            let line = if side == 1 {
                let style = StrokeStyle::new().with_cap(LineCap::Round).with_dash_array([6.0, 4.5]);
                Shape::new().stroke_path_styled(&path, 1.9, &style, color.alpha(0.9))
            } else {
                Shape::new().stroke_path(&path, 2.4, LineCap::Round, *color)
            };
            layer = layer.child(layer_of(format!("milestones/curve/{side}/line"), line));
        }
        layer
    });
    vec![layer]
}

fn tier_grid(ticks: &[Tick], h: f32) -> El {
    let mut layer = el().key("milestones/grid").absolute(0.0, 0.0).w_full().h(h);
    layer = layer.child(columns::soft_line(0.24).key("milestones/grid/base").h(1.5).absolute(0.0, h - 0.75));
    for (i, t) in ticks.iter().enumerate() {
        let alpha = if t.is_tier { 0.115 } else { 0.05 };
        layer = layer.child(
            columns::soft_line(alpha).key(format!("milestones/grid/{i}")).h(1.0).absolute(0.0, t.y),
        );
    }
    layer
}

fn tier_ticks(ticks: &[Tick], axes: &Axes, h: f32) -> El {
    let w = 44.0;
    let mut labels = el().key("milestones/ticks").w(w).h(h);
    if matches!(axes.scale, YScale::Linear(_)) {
        labels = labels.child(
            text("0")
                .key("milestones/tick/base")
                .font(theme::MONO_XS)
                .color(theme::axis())
                .align(Align::End)
                .w(w)
                .absolute(0.0, h - 7.0),
        );
    }
    for (i, t) in ticks.iter().enumerate() {
        labels = labels.child(
            text(columns::tick(t.value))
                .key(format!("milestones/tick/{i}"))
                .font(theme::MONO_XS)
                .color(if t.is_tier { theme::soft() } else { theme::axis() })
                .align(Align::End)
                .w(w)
                .absolute(0.0, t.y - 7.0),
        );
    }
    labels
}

/// Subtle luminous bridge along a milestone tier line connecting the faster
/// model's crossing to the slower model's crossing.
fn tier_bridges(hits: &[Crossing], strokes: [Color; 2]) -> Vec<El> {
    let mut out = Vec::new();
    for &(_, tier) in &MILESTONE_TIERS {
        let a = hits.iter().find(|c| c.side == 0 && c.tier == tier);
        let b = hits.iter().find(|c| c.side == 1 && c.tier == tier);
        let (Some(a), Some(b)) = (a, b) else { continue };
        let gap_pt = (a.x - b.x).abs() / VW * PLOT_PT;
        if gap_pt < 14.0 {
            continue;
        }
        let (leader, left, right) = if a.x <= b.x { (0, a.x, b.x) } else { (1, b.x, a.x) };
        let color = strokes[leader];
        let fx = left / VW;
        let fw = (right - left) / VW;
        out.push(
            el().key(format!("milestones/bridge/{tier}"))
                .absolute_frac(fx, 0.0)
                .mt(a.y - 0.75)
                .w_frac(fw)
                .h(1.5)
                .linear_gradient(PI / 2.0, [(0.0, color.alpha(0.55)), (1.0, color.alpha(0.14))])
                .inert(),
        );
    }
    out
}

/// Native circular crossing and endpoint dots — never squished by a wide canvas.
fn dots(m: &Milestones, hits: &[Crossing], axes: &Axes, strokes: [Color; 2], h: f32) -> Vec<El> {
    let mut out = Vec::new();
    // Terminal dots at each curve's tip so the curve ends cleanly beside its total.
    for (side, g) in [&m.first, &m.second].into_iter().enumerate() {
        if g.daily_cumulative.is_empty() {
            continue;
        }
        let fx = axes.x(g.days_since_first) / VW;
        let y = axes.y(g.total.max(1) as f64, h);
        let c = strokes[side];
        let dot = if side == 0 {
            theme::halo(el().size(6.0, 6.0).radius(3.0).fill(c), c.alpha(0.55), 8.0)
        } else {
            el().size(6.0, 6.0).radius(3.0).fill(Color::BLACK).border(1.5, c)
        };
        out.push(
            dot.key(format!("milestones/tip-dot/{side}"))
                .absolute_frac(fx, 0.0)
                .ml(-3.0)
                .mt(y - 3.0)
                .inert(),
        );
    }
    // Draw side 1 rings first so side 0's solid dot stays legible on a tie.
    for side in [1usize, 0usize] {
        let c = strokes[side];
        for hit in hits.iter().filter(|h| h.side == side) {
            let dot = if side == 0 {
                theme::halo(
                    el().size(9.0, 9.0).radius(4.5).fill(c).border(1.5, Color::BLACK),
                    c.alpha(0.7),
                    10.0,
                )
            } else {
                theme::halo(
                    el().size(9.0, 9.0).radius(4.5).fill(Color::BLACK).border(2.0, c),
                    c.alpha(0.45),
                    8.0,
                )
            };
            out.push(
                dot.key(format!("milestones/dot/{side}/{}", hit.tier))
                    .absolute_frac(hit.x / VW, 0.0)
                    .ml(-4.5)
                    .mt(hit.y - 4.5)
                    .inert(),
            );
        }
    }
    out
}

/// Compute end-total vertical positions with gentle separation when both curves
/// terminate near each other.
fn end_label_ys(m: &Milestones, axes: &Axes, h: f32) -> [Option<(f32, f32)>; 2] {
    let mut pos: [Option<(f32, f32)>; 2] = [&m.first, &m.second].map(|g| {
        if g.daily_cumulative.is_empty() {
            return None;
        }
        let fx = axes.x(g.days_since_first) / VW;
        let y = axes.y(g.total.max(1) as f64, h).clamp(8.0, h - 8.0);
        Some((fx, y))
    });
    if let [Some((fx0, y0)), Some((fx1, y1))] = pos {
        let min_gap = 16.0;
        if (fx0 - fx1).abs() * PLOT_PT < 64.0 && (y0 - y1).abs() < min_gap {
            let mid = (y0 + y1) / 2.0;
            let (top, bot) = if y0 <= y1 {
                ((mid - min_gap / 2.0).max(8.0), (mid + min_gap / 2.0).min(h - 8.0))
            } else {
                ((mid + min_gap / 2.0).min(h - 8.0), (mid - min_gap / 2.0).max(8.0))
            };
            pos[0] = Some((fx0, top));
            pos[1] = Some((fx1, bot));
        }
    }
    pos
}

fn end_totals(m: &Milestones, end_pos: [Option<(f32, f32)>; 2], texts: [Color; 2]) -> Vec<El> {
    let mut out = Vec::new();
    for (side, g) in [&m.first, &m.second].into_iter().enumerate() {
        let Some((fx, y)) = end_pos[side] else { continue };
        out.push(
            text(format::tokens(g.total))
                .key(format!("milestones/end/{side}"))
                .font(theme::MONO_XS)
                .color(texts[side])
                .text_shadow(0.0, 0.0, 8.0, Color::BLACK)
                .absolute_frac(fx, 0.0)
                .w(END_GUTTER - 6.0)
                .ml(10.0)
                .mt(y - 7.0)
                .inert(),
        );
    }
    out
}

fn day_label(days: i64) -> String {
    if days == 0 { "same day".into() } else { format!("{days}d") }
}

fn hit_labels(
    m: &Milestones,
    hits: &[Crossing],
    axes: &Axes,
    end_pos: [Option<(f32, f32)>; 2],
    texts: [Color; 2],
    h: f32,
) -> Vec<El> {
    let pts = [curve_points(&m.first, axes, h), curve_points(&m.second, axes, h)];
    // Track placed label boxes `(center_x_pt, center_y_pt, half_w_pt)` to avoid overlap.
    let mut placed: Vec<(f32, f32, f32)> = Vec::new();
    for (fx, y) in end_pos.into_iter().flatten() {
        placed.push((fx * PLOT_PT + 32.0, y, 26.0));
    }

    let mut out = Vec::new();
    for hit in hits {
        // Exact tie on the same tier: keep one label on the first model's side.
        if hit.side == 1 && hits.iter().any(|o| o.side == 0 && o.tier == hit.tier && o.days == hit.days) {
            continue;
        }
        let other = 1 - hit.side;
        let other_y = curve_y_at(&pts[other], hit.x);
        // Upper curve places its label above its dot; lower curve below.
        let mut above = match other_y {
            Some(oy) if (oy - hit.y).abs() > 2.0 => hit.y < oy,
            _ => hit.side == 0,
        };
        if above && hit.y < 20.0 {
            above = false;
        } else if !above && h - hit.y < 20.0 {
            above = true;
        }

        let x_pt = hit.x / VW * PLOT_PT;
        let collides = |cx: f32, cy: f32, placed: &[(f32, f32, f32)]| {
            let hits_box = placed.iter().any(|&(px, py, phw)| (px - cx).abs() < phw + 18.0 && (py - cy).abs() < 13.0);
            let hits_other_curve = other_y.is_some_and(|oy| (oy - cy).abs() < 8.0);
            hits_box || hits_other_curve
        };
        let y_for = |is_above: bool| if is_above { hit.y - 15.0 } else { hit.y + 14.0 };
        let mut label_y = y_for(above);
        if collides(x_pt, label_y, &placed) {
            let alt = y_for(!above);
            if alt >= 8.0 && alt <= h - 8.0 && !collides(x_pt, alt, &placed) {
                label_y = alt;
                above = !above;
            }
        }
        placed.push((x_pt, label_y, 18.0));

        // On steep upward climbs, nudge above-labels slightly left (and below
        // slightly right) so they sit in clear space off the rising stroke.
        let steep = curve_y_at(&pts[hit.side], (hit.x + 12.0).min(VW))
            .is_some_and(|ny| hit.y - ny > 10.0);
        let slope_nudge = if !steep { 0.0 } else if above { -8.0 } else { 8.0 };

        let fx = hit.x / VW;
        let (ml, align) = if fx < 0.03 {
            (4.0, Align::Start)
        } else if fx > 0.97 {
            (-52.0, Align::End)
        } else {
            (-24.0 + slope_nudge, Align::Center)
        };
        let mt = if above { hit.y - 20.0 } else { hit.y + 8.0 };
        out.push(
            text(day_label(hit.days))
                .key(format!("milestones/hit/{}/{}", hit.side, hit.tier))
                .font(theme::MONO_XXS)
                .color(texts[hit.side])
                .text_shadow(0.0, 0.0, 8.0, Color::BLACK)
                .absolute_frac(fx, 0.0)
                .w(48.0)
                .ml(ml)
                .mt(mt)
                .align(align)
                .inert(),
        );
    }
    out
}

fn x_axis(axes: &Axes) -> El {
    let mut axis = el().key("milestones/x").w_full().h(14.0).mt(10.0);
    let marks: Vec<i64> = [0i64, 1, 2, 5, 10, 25, 50, 100, 200, 365, 730]
        .into_iter()
        .filter(|&d| d <= axes.max_day)
        .collect();
    let mut kept: Vec<i64> = Vec::new();
    for &d in &marks {
        if kept.last().is_none_or(|&p| axes.x(d) - axes.x(p) > 55.0) {
            kept.push(d);
        }
    }
    // Ground the right end of the axis when room remains after the last round mark.
    if kept.last().is_none_or(|&p| axes.x(axes.max_day) - axes.x(p) > 65.0) {
        kept.push(axes.max_day);
    }
    for (n, d) in kept.iter().copied().enumerate() {
        let fx = axes.x(d) / VW;
        let (ml, align) = if d == 0 {
            (0.0, Align::Start)
        } else if fx > 0.96 {
            (-60.0, Align::End)
        } else {
            (-30.0, Align::Center)
        };
        axis = axis.child(
            text(format!("{d}d"))
                .key(format!("milestones/x/{n}"))
                .font(theme::MONO_XS)
                .color(theme::axis())
                .absolute_frac(fx, 0.0)
                .w(60.0)
                .ml(ml)
                .align(align),
        );
    }
    axis
}

fn hover_marks(m: &Milestones, axes: &Axes, strokes: [Color; 2], h: f32, day: usize) -> Vec<El> {
    let fx = axes.x(day as i64) / VW;
    let mut out = vec![
        el().key("milestones/cursor")
            .absolute_frac(fx, 0.0)
            .w(1.0)
            .h(h)
            .linear_gradient(
                PI,
                [
                    (0.0, Color::TRANSPARENT),
                    (0.06, Color::WHITE.alpha(0.32)),
                    (0.94, Color::WHITE.alpha(0.32)),
                    (1.0, Color::TRANSPARENT),
                ],
            )
            .frame_motion(motion::GLIDE)
            .inert(),
    ];
    for (side, g) in [&m.first, &m.second].into_iter().enumerate() {
        let Some(&v) = g.daily_cumulative.get(day) else { continue };
        let y = axes.y(v.max(1) as f64, h);
        let c = strokes[side];
        out.push(
            theme::halo(
                el().size(8.0, 8.0).radius(4.0).fill(Color::WHITE).border(2.0, c),
                c.alpha(0.75),
                10.0,
            )
            .key(format!("milestones/hover-dot/{side}"))
            .absolute_frac(fx, 0.0)
            .ml(-4.0)
            .mt(y - 4.0)
            .inert(),
        );
    }
    out
}

fn tooltip(m: &Milestones, names: [&str; 2], strokes: [Color; 2], axes: &Axes, day: usize) -> El {
    let w = 212.0;
    let line = |g: &ModelGrowth, name: &str, color: Color, outlined: bool| {
        let value = g
            .daily_cumulative
            .get(day)
            .map(|v| format::tokens(*v))
            .unwrap_or_else(|| "—".into());
        row()
            .justify_between()
            .gap(16.0)
            .items_center()
            .child(
                row()
                    .items_center()
                    .gap(7.0)
                    .child(
                        el().size(6.0, 6.0)
                            .radius(3.0)
                            .fill(if outlined { color.alpha(0.2) } else { color })
                            .border(if outlined { 1.0 } else { 0.0 }, color),
                    )
                    .child(text(name.to_string()).font(theme::MONO_XS).color(theme::dim())),
            )
            .child(text(value).font(theme::MONO_SM).color(theme::bright()))
    };
    let va = m.first.daily_cumulative.get(day).copied().unwrap_or(0);
    let vb = m.second.daily_cumulative.get(day).copied().unwrap_or(0);
    let tip = columns::tip("milestones", w)
        .child(
            text(if day == 0 {
                "first day of measured use".to_string()
            } else {
                format!("day {day} since first use")
            })
            .font(theme::LABEL)
            .color(theme::dim()),
        )
        .child(
            text(format!("{} tokens", format::tokens_exact(va.max(vb))))
                .font(theme::SMALL_STAT)
                .color(theme::bright())
                .mt(5.0)
                .mb(9.0),
        )
        .child(line(&m.first, names[0], strokes[0], false).mb(4.0))
        .child(line(&m.second, names[1], strokes[1], true));
    let fx = axes.x(day as i64) / VW;
    if fx > 0.55 {
        tip.absolute_frac(fx, 0.0).ml(-w - 18.0)
    } else {
        tip.absolute_frac(fx, 0.0).ml(18.0)
    }
}

fn hover_layer(axes: &Axes, h: f32) -> El {
    let max_day = axes.max_day;
    el().key("milestones/hover")
        .absolute(0.0, 0.0)
        .w_full()
        .h(h)
        .on_pointer_move_local(move |s: &mut State, e, _tx| {
            if e.w <= 0.0 {
                return;
            }
            // The sqrt axis inverts to a square on the way back.
            let f = (e.x / e.w).clamp(0.0, 1.0);
            let day = (f * f * max_day as f32).round() as usize;
            if s.compare.milestone_hover != Some(day) {
                s.compare.milestone_hover = Some(day);
            }
        })
        .on_hover_change(move |s: &mut State, inside, _tx| {
            if !inside && s.compare.milestone_hover.is_some() {
                s.compare.milestone_hover = None;
            }
        })
}

pub fn view(
    m: &Milestones,
    names: [&str; 2],
    colors: [Color; 2],
    texts: [Color; 2],
    scale: MilestoneScale,
    hover: Option<usize>,
    height: f32,
) -> El {
    let h = height.max(160.0);
    let empty = m.first.daily_cumulative.is_empty() && m.second.daily_cumulative.is_empty();
    if empty {
        return col()
            .key("milestones/chart")
            .w_full()
            .h(h)
            .mt(18.0)
            .center()
            .child(text("no measured usage yet").font(theme::LABEL).color(theme::dim()));
    }
    let axes = Axes::of(m, scale);
    let ticks = y_ticks(&axes, h);
    let strokes = [stroke_color(colors[0]), stroke_color(colors[1])];
    let same_family = same_color(colors[0], colors[1]);
    let hits = crossings(m, &axes, h);
    let end_pos = end_label_ys(m, &axes, h);
    let hover = hover.filter(|&d| d as i64 <= axes.max_day);

    let mut plot = el().key("milestones/plot").w_full().h(h).child(tier_grid(&ticks, h));
    plot = plot.children(tier_bridges(&hits, strokes));
    plot = plot.children(curves(m, &axes, strokes, same_family, h));
    plot = plot.children(dots(m, &hits, &axes, strokes, h));
    plot = plot.children(hit_labels(m, &hits, &axes, end_pos, texts, h));
    plot = plot.children(end_totals(m, end_pos, texts));
    if let Some(d) = hover {
        plot = plot.children(hover_marks(m, &axes, strokes, h, d));
        plot = plot.child(tooltip(m, names, strokes, &axes, d));
    }
    plot = plot.child(hover_layer(&axes, h));

    row()
        .key("milestones/chart")
        .w_full()
        .gap(12.0)
        .mt(14.0)
        .child(tier_ticks(&ticks, &axes, h))
        .child(col().grow(1.0).min_w(0.0).pr(END_GUTTER).child(plot).child(x_axis(&axes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(daily: Vec<i64>) -> ModelGrowth {
        let total = daily.last().copied().unwrap_or(0);
        let mut hits = Vec::new();
        let mut next_tier = None;
        for &(target, tier) in &MILESTONE_TIERS {
            match daily.iter().position(|&c| c >= target) {
                Some(i) => hits.push(MilestoneHit { tier, target, days: i as i64 }),
                None => {
                    next_tier = Some((tier, target, total));
                    break;
                }
            }
        }
        ModelGrowth {
            first_date: "2026-09-01".into(),
            days_since_first: daily.len().saturating_sub(1) as i64,
            daily_cumulative: daily,
            hits,
            total,
            next_tier,
        }
    }

    #[test]
    fn log_floor_drops_empty_sameday_basement() {
        let ms = Milestones {
            first: model(vec![58_000_000, 115_000_000, 520_000_000, 1_100_000_000, 2_500_000_000]),
            second: model(vec![40_000_000, 52_000_000, 105_000_000, 132_000_000]),
        };
        let axes = Axes::of(&ms, MilestoneScale::Log);
        let YScale::Log { floor_log, top_log } = axes.scale else { panic!("expected log") };
        assert!(floor_log > 7.3, "floor should hug 40M, not sit at 316K: {floor_log}");
        assert!(top_log > 9.4 && top_log < 9.7, "top should hug 2.5B: {top_log}");
        // The lowest curve point sits in the bottom 15% of the plot — no empty basement.
        let y_start = axes.y(40_000_000.0, 330.0);
        assert!(y_start > 330.0 * 0.85, "40M should sit near the bottom: {y_start}");
        assert_eq!(day0_note(&ms).as_deref(), Some("both passed 1m & 10m on day 0"));
    }

    #[test]
    fn stray_tiny_day0_ping_does_not_drag_floor_below_100k() {
        let ms = Milestones {
            first: model(vec![4_000, 50_000_000, 1_200_000_000]),
            second: model(vec![40_000_000, 120_000_000]),
        };
        let axes = Axes::of(&ms, MilestoneScale::Log);
        let YScale::Log { floor_log, .. } = axes.scale else { panic!("expected log") };
        assert!((floor_log - FLOOR_MIN_LOG).abs() < 1e-6);
    }

    #[test]
    fn tiny_models_under_1m_still_fit_their_own_range() {
        let ms = Milestones {
            first: model(vec![120_000, 600_000]),
            second: model(vec![50_000, 200_000]),
        };
        let axes = Axes::of(&ms, MilestoneScale::Log);
        let YScale::Log { floor_log, top_log } = axes.scale else { panic!("expected log") };
        assert!(floor_log < 4.7 && top_log < 6.0);
        assert!(day0_note(&ms).is_none());
    }

    #[test]
    fn crossing_sits_on_segment_and_skips_day0_floating_dots() {
        let ms = Milestones {
            first: model(vec![58_000_000, 120_000_000, 550_000_000]),
            second: model(vec![40_000_000, 60_000_000, 105_000_000]),
        };
        let h = 330.0;
        let axes = Axes::of(&ms, MilestoneScale::Log);
        let hits = crossings(&ms, &axes, h);
        // Day-0 hits (1m, 10m) never produce detached floating dots.
        assert!(hits.iter().all(|c| c.days > 0));
        // Every kept crossing lies right on the drawn polyline segment at its tier's y.
        let pts = [curve_points(&ms.first, &axes, h), curve_points(&ms.second, &axes, h)];
        for c in &hits {
            let target = MILESTONE_TIERS.iter().find(|&&(_, t)| t == c.tier).unwrap().0;
            assert!((c.y - axes.y(target as f64, h)).abs() < 0.01);
            let on_curve = curve_y_at(&pts[c.side], c.x).expect("crossing inside curve span");
            assert!((on_curve - c.y).abs() < 0.05, "dot drifted off curve: {on_curve} vs {}", c.y);
        }
    }

    #[test]
    fn close_end_totals_separate_vertically() {
        let ms = Milestones {
            first: model(vec![10_000_000, 100_000_000]),
            second: model(vec![10_000_000, 99_000_000]),
        };
        let axes = Axes::of(&ms, MilestoneScale::Log);
        let pos = end_label_ys(&ms, &axes, 330.0);
        let y0 = pos[0].unwrap().1;
        let y1 = pos[1].unwrap().1;
        assert!((y0 - y1).abs() >= 15.9, "end labels overlapped: {y0} vs {y1}");
    }
}
