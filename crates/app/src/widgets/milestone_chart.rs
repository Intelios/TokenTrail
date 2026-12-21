//! The milestone race: both models' cumulative measured tokens since each
//! one's first use, aligned at day zero on a log scale. The slope is the
//! speed; where a curve crosses a tier line, a dot carries the days it took.
//! The first model draws solid, the second dashed, as the token race pairs
//! them. Segments stay straight in log space — a smoothed curve could cross
//! a tier line ahead of the crossing it is meant to mark.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rune::{Align, Color, El, LineCap, Path, Shape, StrokeStyle, canvas, col, el, row, text};
use tt_core::pages::compare::{Milestones, ModelGrowth};

use crate::format;
use crate::motion;
use crate::state::State;
use crate::theme;
use crate::widgets::columns::{self, VW};

/// The log axis never starts lower than this, so a model still under 1M has
/// its whole curve in view instead of a basement of empty gridlines.
const FLOOR_LOG: f64 = 5.5;
/// Headroom above the highest line or total, in log10: end totals sit beside
/// their curve's end, not above it, so the top needs only a breath.
const HEADROOM: f64 = 0.1;

struct Axes {
    max_day: i64,
    floor_log: f64,
    top_log: f64,
}

impl Axes {
    fn of(m: &Milestones) -> Axes {
        let max_day = m.first.days_since_first.max(m.second.days_since_first).max(1);
        let highest_total = m.first.total.max(m.second.total) as f64;
        // The axis tops out just above the bigger total: a pair of young
        // models uses the whole plot instead of a basement strip under a 1b
        // line neither is anywhere near.
        let top_log = (highest_total.max(1.0).log10() + HEADROOM).max(FLOOR_LOG + 1.0);
        Axes { max_day, floor_log: FLOOR_LOG, top_log }
    }

    /// X of a day since first use, in `VW` units. The day axis is square-root
    /// scaled: real models reach their milestones inside the first week, so
    /// the early days — where every crossing is — get the room a linear axis
    /// spends on the flat tail of a long history.
    fn x(&self, day: i64) -> f32 {
        ((day as f64 / self.max_day as f64).sqrt() * VW as f64) as f32
    }

    /// Y of a token count in a plot `h` tall, clamped into it.
    fn y(&self, tokens: f64, h: f32) -> f32 {
        let log = tokens.max(1.0).log10().clamp(self.floor_log, self.top_log);
        h - ((log - self.floor_log) / (self.top_log - self.floor_log)) as f32 * h
    }
}

fn curve_points(g: &ModelGrowth, axes: &Axes, h: f32) -> Vec<[f32; 2]> {
    g.daily_cumulative
        .iter()
        .enumerate()
        .map(|(i, &v)| [axes.x(i as i64), axes.y(v.max(1) as f64, h)])
        .collect()
}

fn path_of(pts: &[[f32; 2]]) -> Path {
    let Some(first) = pts.first() else { return Path::new() };
    let mut path = Path::new().move_to(*first);
    if pts.len() == 1 {
        // A model seen on one day still leaves a dash of a line.
        return path.line_to([first[0] + VW / 200.0, first[1]]);
    }
    for p in &pts[1..] {
        path = path.line_to(*p);
    }
    path
}

fn curves(m: &Milestones, axes: &Axes, colors: [Color; 2], h: f32) -> Vec<El> {
    let mut version = DefaultHasher::new();
    (h.to_bits(), axes.max_day, axes.top_log.to_bits()).hash(&mut version);
    for g in [&m.first, &m.second] {
        g.daily_cumulative.hash(&mut version);
    }
    for c in colors {
        [c.r, c.g, c.b, c.a].map(f32::to_bits).hash(&mut version);
    }
    let sides: Vec<(Vec<[f32; 2]>, Color)> = [&m.first, &m.second]
        .into_iter()
        .enumerate()
        .map(|(i, g)| (curve_points(g, axes, h), colors[i]))
        .collect();
    let layer = rune::memo("milestones/curves".to_string(), version.finish(), move || {
        let mut layer = el().key("milestones/curves").absolute(0.0, 0.0).w_full().h(h);
        for (side, (pts, color)) in sides.into_iter().enumerate() {
            if pts.is_empty() {
                continue;
            }
            let path = path_of(&pts);
            let layer_of = |key: &str, shape: Shape| {
                canvas(shape.view_box(VW, h))
                    .key(format!("milestones/curve/{side}/{key}"))
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h(h)
            };
            layer = layer.child(theme::glow(
                layer_of("glow", Shape::new().stroke_path(&path, 4.6, LineCap::Round, color.alpha(0.16))),
                color,
                7.0,
            ));
            let line = if side == 1 {
                let style = StrokeStyle::new().with_cap(LineCap::Round).with_dash_array([5.0, 4.0]);
                Shape::new().stroke_path_styled(&path, 1.9, &style, color.alpha(0.85))
            } else {
                Shape::new().stroke_path(&path, 2.4, LineCap::Round, color)
            };
            layer = layer.child(layer_of("line", line));
        }
        layer
    });
    vec![layer]
}

fn tier_grid(axes: &Axes, h: f32) -> El {
    let mut layer = el().key("milestones/grid").absolute(0.0, 0.0).w_full().h(h);
    // The baseline, then one line per power of ten in view.
    let base = el().key("milestones/grid/base").w_full().h(1.5).absolute(0.0, h - 0.75).fill(Color::WHITE.alpha(0.3));
    layer = layer.child(base);
    let mut pow = FLOOR_LOG.ceil() as i32;
    while (pow as f64) < axes.top_log {
        let y = axes.y(10f64.powi(pow), h);
        layer = layer.child(
            el().key(format!("milestones/grid/1e{pow}")).w_full().h(1.0).absolute(0.0, y).fill(Color::WHITE.alpha(0.075)),
        );
        pow += 1;
    }
    layer
}

fn tier_ticks(axes: &Axes, h: f32) -> El {
    let w = 44.0;
    let mut labels = el().key("milestones/ticks").w(w).h(h);
    let mut pow = FLOOR_LOG.ceil() as i32;
    while (pow as f64) < axes.top_log {
        let v = 10f64.powi(pow) as i64;
        labels = labels.child(
            text(format::tokens(v))
                .key(format!("milestones/tick/1e{pow}"))
                .font(theme::MONO_XS)
                .color(theme::axis())
                .align(Align::End)
                .w(w)
                .absolute(0.0, axes.y(v as f64, h) - 7.0),
        );
        pow += 1;
    }
    labels
}

fn dots(m: &Milestones, axes: &Axes, colors: [Color; 2], h: f32) -> Vec<El> {
    let mut out = Vec::new();
    for (side, g) in [&m.first, &m.second].into_iter().enumerate() {
        if g.hits.is_empty() {
            continue;
        }
        let color = colors[side];
        let mut shape = Shape::new();
        for hit in &g.hits {
            let c = [axes.x(hit.days), axes.y(hit.target as f64, h)];
            if side == 0 {
                shape = shape.fill_path(&Path::arc(c, 4.4, 0.0, std::f32::consts::TAU).close(), color);
            } else {
                shape = shape
                    .fill_path(&Path::arc(c, 4.4, 0.0, std::f32::consts::TAU).close(), Color::BLACK)
                    .stroke_path(&Path::arc(c, 4.4, 0.0, std::f32::consts::TAU).close(), 1.8, LineCap::Round, color);
            }
        }
        out.push(theme::glow(
            canvas(shape.view_box(VW, h))
                .key(format!("milestones/dots/{side}"))
                .absolute(0.0, 0.0)
                .w_full()
                .h(h),
            color.alpha(0.5),
            6.0,
        ));
    }
    out
}

fn day_label(days: i64) -> String {
    if days == 0 { "same day".into() } else { format!("{days}d") }
}

fn hit_labels(m: &Milestones, axes: &Axes, colors: [Color; 2], h: f32) -> Vec<El> {
    let mut out = Vec::new();
    // The first model's labels sit above its dots, the second's below. Near
    // the y axis both step right and stack — the first above, the second
    // below it — so two `same day`s read as a pair instead of colliding.
    for (side, g) in [&m.first, &m.second].into_iter().enumerate() {
        for hit in &g.hits {
            let other = if side == 0 { &m.second } else { &m.first };
            // A tie is one label, the leader's side carrying it.
            if side == 1 && other.hits.iter().any(|o| o.tier == hit.tier && o.days == hit.days) {
                continue;
            }
            let fx = axes.x(hit.days) / VW;
            let fy = axes.y(hit.target as f64, h) / h;
            let near_origin = fx < 0.06;
            let above = (side == 0) != near_origin;
            let label = text(day_label(hit.days))
                .key(format!("milestones/hit/{side}/{}", hit.tier))
                .font(theme::MONO_XXS)
                .color(if side == 0 { colors[0].alpha(0.9) } else { theme::axis() })
                .absolute_frac(fx, fy)
                .w(90.0);
            let label = if near_origin {
                label.ml(10.0).mt(if side == 0 { -17.0 } else { -3.0 })
            } else if above {
                label.ml(-6.0).mt(-18.0)
            } else {
                label.ml(-10.0).mt(9.0)
            };
            out.push(label);
        }
    }
    out
}

fn end_totals(m: &Milestones, axes: &Axes, colors: [Color; 2], h: f32) -> Vec<El> {
    let mut out = Vec::new();
    for (side, g) in [&m.first, &m.second].into_iter().enumerate() {
        if g.daily_cumulative.is_empty() {
            continue;
        }
        let fx = axes.x(g.days_since_first) / VW;
        let fy = axes.y(g.total.max(1) as f64, h) / h;
        // Totals sit inside the plot, left of their curve's end: a curve that
        // runs to today ends at the plot's edge, where a label outside it
        // would clip away.
        out.push(
            text(format::tokens(g.total))
                .key(format!("milestones/end/{side}"))
                .font(theme::MONO_XS)
                .color(colors[side])
                .absolute_frac(fx, fy)
                .w(70.0)
                .ml(-76.0)
                .mt(-7.0)
                .align(Align::End),
        );
    }
    out
}

fn x_axis(axes: &Axes) -> El {
    let mut axis = el().key("milestones/x").w_full().h(14.0).mt(10.0);
    // Round days the square-root axis spreads apart: dense early, sparse late.
    let marks: Vec<i64> = [0i64, 1, 2, 5, 10, 25, 50, 100, 200, 365, 730]
        .into_iter()
        .filter(|&d| d <= axes.max_day)
        .collect();
    // Where two marks would crowd, the later one yields — the sqrt axis puts
    // far more room between early marks than between late ones.
    let mut kept: Vec<i64> = Vec::new();
    for &d in &marks {
        if kept.last().is_none_or(|&p| axes.x(d) - axes.x(p) > 55.0) {
            kept.push(d);
        }
    }
    let marks = kept;
    for (n, d) in marks.iter().copied().enumerate() {
        axis = axis.child(
            text(format!("{d}d"))
                .key(format!("milestones/x/{n}"))
                .font(theme::MONO_XS)
                .color(theme::axis())
                .absolute_frac(axes.x(d) / VW, 0.0)
                .w(60.0)
                .ml(-30.0)
                .align(Align::Center),
        );
    }
    axis
}

fn tooltip(m: &Milestones, names: [&str; 2], colors: [Color; 2], axes: &Axes, day: usize) -> El {
    let w = 208.0;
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
                    .child(el().size(6.0, 6.0).radius(3.0).fill(if outlined { color.alpha(0.2) } else { color }).border(if outlined { 1.0 } else { 0.0 }, color))
                    .child(text(name.to_string()).font(theme::MONO_XS).color(theme::dim())),
            )
            .child(text(value).font(theme::MONO_SM).color(theme::bright()))
    };
    let tip = columns::tip("milestones", w)
        .child(
            text(if day == 0 { "first day of measured use".to_string() } else { format!("day {day} since first use") })
                .font(theme::LABEL)
                .color(theme::dim()),
        )
        .child(text(format!("{} tokens", format::tokens_exact(m.first.daily_cumulative.get(day).copied().unwrap_or(0).max(m.second.daily_cumulative.get(day).copied().unwrap_or(0)))))
            .font(theme::SMALL_STAT)
            .color(theme::bright())
            .mt(5.0)
            .mb(9.0))
        .child(line(&m.first, names[0], colors[0], false).mb(4.0))
        .child(line(&m.second, names[1], colors[1], true));
    // Beside the cursor, on whichever side has room.
    let fx = axes.x(day as i64) / VW;
    if fx > 0.55 { tip.absolute_frac(fx, 0.0).ml(-w - 18.0) } else { tip.absolute_frac(fx, 0.0).ml(18.0) }
}

fn cursor(axes: &Axes, h: f32, day: usize) -> El {
    el().key("milestones/cursor")
        .absolute_frac(axes.x(day as i64) / VW, 0.0)
        .w(1.5)
        .h(h)
        .fill(Color::WHITE.alpha(0.14))
        .frame_motion(motion::GLIDE)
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

pub fn view(m: &Milestones, names: [&str; 2], colors: [Color; 2], hover: Option<usize>, height: f32) -> El {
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
    let axes = Axes::of(m);
    let hover = hover.filter(|&d| d as i64 <= axes.max_day);

    let mut plot = el().key("milestones/plot").w_full().h(h).child(tier_grid(&axes, h));
    if let Some(d) = hover {
        plot = plot.child(cursor(&axes, h, d));
    }
    plot = plot.children(curves(m, &axes, colors, h));
    plot = plot.children(dots(m, &axes, colors, h));
    plot = plot.children(hit_labels(m, &axes, colors, h));
    plot = plot.children(end_totals(m, &axes, colors, h));
    if let Some(d) = hover {
        plot = plot.child(tooltip(m, names, colors, &axes, d));
    }
    plot = plot.child(hover_layer(&axes, h));

    row()
        .key("milestones/chart")
        .w_full()
        .gap(12.0)
        .mt(14.0)
        .child(tier_ticks(&axes, h))
        .child(col().grow(1.0).min_w(0.0).child(plot).child(x_axis(&axes)))
}
