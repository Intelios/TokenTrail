//! Daily columns, as TT1 drew them, in the void. Shared by the Overview's
//! chart (harnesses stacked) and a model card's (one colour).
//!
//! What TT1 got right, kept: solid bars on a value axis whose top is the
//! first round step at or above the peak, so the busiest day stands full
//! height and every drop reads; gridlines at each step over a grounded
//! baseline; a spine from the first active day to the last with idle runs
//! of three days or more folded into one quiet column (`pages::fold_quiet`);
//! bars growing in from the left; a band that glides to the hovered column.
//! What the void adds: the glow, soft-ended lines, a frosted tooltip.

use std::f32::consts::{FRAC_PI_2, PI};

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rune::{Align, Anim, Color, Edge, El, Path, Transition, col, el, text};
use tt_core::pages::Column;

use crate::format;
use crate::motion;
use crate::state::State;
use crate::theme;

/// The width the charts' canvases draw in; layouts work in fractions of it.
pub const VW: f32 = 1000.0;
/// A folded run is wider than a day, as the mockups draw it, so its label
/// has room.
const QUIET_W: f32 = 2.4;
/// TT1's columns: bars fill 72 % of their slot, never wider than 40 pt.
const BAR_FILL: f32 = 0.72;
pub const BAR_MAX: f32 = 40.0;

/// Where each column sits, as fractions of the plot's width.
pub struct Geometry {
    pub cols: Vec<Column>,
    pub x: Vec<f32>,
    pub w: Vec<f32>,
}

impl Geometry {
    pub fn new(cols: Vec<Column>) -> Geometry {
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

    /// A column's middle, in `VW` units.
    pub fn center(&self, k: usize) -> f32 {
        (self.x[k] + self.w[k] / 2.0) * VW
    }

    /// The last calendar day a column stands for.
    pub fn last_day(&self, k: usize) -> usize {
        match self.cols[k] {
            Column::Day(i) => i,
            Column::Quiet { first, days } => first + days - 1,
        }
    }

    /// The column a day falls in, folded or not. Days outside the spine take
    /// its nearest end. `None` only when there are no columns.
    pub fn holding(&self, i: usize) -> Option<usize> {
        (0..self.cols.len()).find(|&k| i <= self.last_day(k)).or(self.cols.len().checked_sub(1))
    }

    /// The column of a day, if it has one of its own.
    pub fn of_day(&self, i: usize) -> Option<usize> {
        self.cols.iter().position(|c| *c == Column::Day(i))
    }
}

/// TT1's value axis: a round step that gives four to six gridlines, the top
/// the first step at or above the peak.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    pub step: f64,
    pub top: f64,
}

impl Scale {
    pub fn new(max: f64) -> Scale {
        let max = max.max(1.0);
        let mag = 10f64.powf((max / 5.0).log10().floor());
        let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| max / s <= 6.0).unwrap_or(mag * 10.0).max(1.0);
        Scale { step, top: (max / step).ceil().max(1.0) * step }
    }

    /// Height of `v` above the baseline, in points of a plot `h` tall.
    pub fn y(&self, v: f64, h: f32) -> f32 {
        h - (v / self.top) as f32 * h
    }

    pub fn levels(&self) -> Vec<f64> {
        let n = (self.top / self.step).round() as usize;
        (0..=n).map(|k| k as f64 * self.step).collect()
    }
}

/// A line that fades out at both ends: the void has no hard edges.
pub fn soft_line(alpha: f32) -> El {
    el().w_full().linear_gradient(
        PI / 2.0,
        [(0.0, Color::TRANSPARENT), (0.06, Color::WHITE.alpha(alpha)), (0.94, Color::WHITE.alpha(alpha)), (1.0, Color::TRANSPARENT)],
    )
}

/// Gridlines at each step, and the baseline brighter under them all.
pub fn grid(key: &str, scale: &Scale, h: f32) -> El {
    let mut layer = el().key(format!("{key}/grid")).absolute(0.0, 0.0).w_full().h(h);
    for (k, v) in scale.levels().into_iter().enumerate() {
        let y = scale.y(v, h);
        layer = layer.child(if v == 0.0 {
            soft_line(0.3).key(format!("{key}/grid/base")).h(1.5).absolute(0.0, y - 0.75)
        } else {
            soft_line(0.075).key(format!("{key}/grid/{k}")).h(1.0).absolute(0.0, y)
        });
    }
    layer
}

/// The value labels beside the grid, each level with its line.
pub fn ticks(key: &str, scale: &Scale, h: f32, color: Color, align: Align) -> El {
    let w = 44.0;
    let mut labels = el().key(format!("{key}/ticks")).w(w).h(h);
    for (k, v) in scale.levels().into_iter().enumerate() {
        let label = if v == 0.0 { "0".to_string() } else { tick(v) };
        labels = labels.child(
            text(label)
                .key(format!("{key}/tick/{k}"))
                .font(theme::MONO_XS)
                .color(color)
                .align(align)
                .w(w)
                .absolute(0.0, scale.y(v, h) - 7.0),
        );
    }
    labels
}

/// An axis level: whole steps read "8M", not "8.0M".
pub fn tick(v: f64) -> String {
    let t = format::tokens(v.round() as i64);
    match t.find(".0") {
        Some(i) if t[i + 2..].starts_with(|c: char| c.is_alphabetic()) => format!("{}{}", &t[..i], &t[i + 2..]),
        _ => t,
    }
}

/// A column's parts: each value with its colour, bottom first.
type Parts = Vec<(f64, Color)>;

/// The bars: each day column's parts stacked from the baseline (first part
/// lowest), solid, in a slot centred in its column. They grow in from the
/// left, out of a baseline that clips them, when they first show.
///
/// Built once per data (`rune::memo`): hovering never rebuilds them, the
/// hovered column lights up through `lit`. Each bar is one box, its parts and
/// its glow (in its biggest part's colour) drawn with it, so a year of them
/// grows in without a blur pass or a clip between them.
pub fn bars(key: &str, geo: &Geometry, h: f32, scale: &Scale, dates: &[String], stack: &dyn Fn(usize) -> Vec<(f64, Color)>) -> El {
    // (column, day, its parts) for every day column.
    let cols: Vec<(usize, usize, Parts)> = geo
        .cols
        .iter()
        .enumerate()
        .filter_map(|(k, c)| if let Column::Day(i) = *c { Some((k, i, stack(i))) } else { None })
        .collect();
    let mut version = DefaultHasher::new();
    (h.to_bits(), scale.top.to_bits(), geo.cols.len()).hash(&mut version);
    for (k, i, parts) in &cols {
        (k, &dates[*i], geo.x[*k].to_bits(), geo.w[*k].to_bits()).hash(&mut version);
        for (v, c) in parts {
            (v.to_bits(), [c.r, c.g, c.b, c.a].map(f32::to_bits)).hash(&mut version);
        }
    }
    rune::memo(format!("{key}/bars"), version.finish(), || {
        let spread = (geo.cols.len() as f32 * 0.008).min(motion::GROW_SPREAD);
        let slots = cols.into_iter().filter_map(|(k, i, parts)| {
            let parts: Vec<(f64, Color)> = parts.into_iter().filter(|(v, _)| *v > 0.0).collect();
            let &(_, lead) = parts.iter().max_by(|a, b| a.0.total_cmp(&b.0))?;
            let total: f64 = parts.iter().map(|(v, _)| v).sum();
            let bar_h = (h - scale.y(total, h)).max(2.0);
            let bar = theme::halo(stacked(bar_shape(bar_h), bar_h, &parts, total), lead.alpha(0.4), 7.0)
                .key(format!("{key}/bar/{}", dates[i]))
                .transition(Transition::move_edge(Edge::Bottom))
                .transition_motion(motion::GROW, Anim::INSTANT)
                .enter_delay(spread * k as f32 / geo.cols.len() as f32);
            Some(slot(geo, k, h).key(format!("{key}/slot/{}", dates[i])).child(bar))
        });
        el().absolute(0.0, 0.0).w_full().h(h).clip_y().children(slots)
    })
}

/// The most colour stops a gradient holds (Rune's), two to a part.
const MAX_STOPS: usize = 16;

/// `bar` filled with its parts, the first lowest: hard stops down one box, or
/// boxes of their own for a day of more parts than a gradient holds.
fn stacked(bar: El, bar_h: f32, parts: &[(f64, Color)], total: f64) -> El {
    if let [(_, color)] = parts {
        return bar.fill(*color);
    }
    if parts.len() * 2 > MAX_STOPS {
        return bar
            .clip_corners([BAR_R, BAR_R, 0.0, 0.0])
            .children(parts.iter().rev().map(|(v, color)| el().w_full().h(bar_h * (*v / total) as f32).fill(*color)));
    }
    let mut stops = Vec::with_capacity(parts.len() * 2);
    let mut at = 0.0;
    for (v, color) in parts.iter().rev() {
        stops.push(((at / total) as f32, *color));
        at += v;
        stops.push(((at / total) as f32, *color));
    }
    bar.linear_gradient(PI, stops)
}

/// A column's full-height slot, its bar standing at the foot.
pub fn slot(geo: &Geometry, k: usize, h: f32) -> El {
    col().absolute_frac(geo.x[k], 0.0).w_frac(geo.w[k]).h(h).justify_end().items_center()
}

/// How round a bar's top is.
const BAR_R: f32 = 2.5;

/// TT1's bar: 72 % of its slot, never wider than 40 pt, its top rounded.
fn bar_shape(h: f32) -> El {
    col().w_frac(BAR_FILL).max_w(BAR_MAX).min_w(1.0).h(h).corners([BAR_R, BAR_R, 0.0, 0.0])
}

/// The hovered column lit: a pale sheen that fades in over its bar and out
/// again where it is. Only the band travels: a sheen crossing the gap between
/// two wide columns reads as a bar that isn't there.
pub fn lit(key: &str, geo: &Geometry, h: f32, scale: &Scale, total: f64, k: usize) -> El {
    let bar_h = if total > 0.0 { (h - scale.y(total, h)).max(2.0) } else { 0.0 };
    slot(geo, k, h)
        .key(format!("{key}/lit/{k}"))
        .transition(Transition::opacity())
        .transition_motion(motion::LIGHT, motion::LIGHT)
        .child(bar_shape(bar_h).fill(Color::WHITE.alpha(0.26)))
}

/// About how wide a plot is, in points, for deciding what fits in it.
const PLOT_PT: f32 = 1060.0;

/// Quiet runs: a visible band each, full height, the run's length standing
/// up in it. A band too narrow for its label, or too near the last one
/// labelled, keeps it for its tooltip, so sparse months never stack labels
/// on each other.
pub fn quiet(key: &str, geo: &Geometry, h: f32, dates: &[String]) -> Vec<El> {
    let mut last_label = f32::NEG_INFINITY;
    geo.cols
        .iter()
        .enumerate()
        .filter_map(|(k, c)| {
            let Column::Quiet { first, days } = *c else { return None };
            let at = geo.center(k) / VW * PLOT_PT;
            let labelled = geo.w[k] * PLOT_PT >= 6.0 && at - last_label >= 16.0;
            if labelled {
                last_label = at;
            }
            let band = col()
                .key(format!("{key}/quiet/{}", dates[first]))
                .absolute_frac(geo.x[k], 0.0)
                .w_frac(geo.w[k])
                .h(h)
                .center()
                .radius(6.0)
                .linear_gradient(PI, [(0.0, Color::WHITE.alpha(0.02)), (0.5, Color::WHITE.alpha(0.05)), (1.0, Color::WHITE.alpha(0.095))]);
            Some(if labelled {
                band.child(
                    text(format!("{days} quiet {}", if days == 1 { "day" } else { "days" }))
                        .font(theme::MONO_XXS)
                        .color(theme::axis())
                        .w(110.0)
                        .align(Align::Center)
                        .rotate(-FRAC_PI_2),
                )
            } else {
                band
            })
        })
        .collect()
}

/// The band behind the hovered column; it glides from one to the next.
pub fn band(key: &str, geo: &Geometry, h: f32, k: usize) -> El {
    el().key(format!("{key}/band"))
        .absolute_frac(geo.x[k], 0.0)
        .w_frac(geo.w[k])
        .h(h)
        .radius(6.0)
        .linear_gradient(PI, [(0.0, Color::WHITE.alpha(0.0)), (0.35, Color::WHITE.alpha(0.05)), (1.0, Color::WHITE.alpha(0.07))])
        .frame_motion(motion::GLIDE)
}

/// The layer that reads which column is under the pointer and hands it to
/// `set` (`None` when the pointer leaves).
pub fn pointer(key: &str, geo: &Geometry, h: f32, set: fn(&mut State, Option<usize>)) -> El {
    let x = geo.x.clone();
    let n = geo.cols.len();
    el().key(format!("{key}/hover"))
        .absolute(0.0, 0.0)
        .w_full()
        .h(h)
        .on_pointer_move_local(move |s: &mut State, e, _tx| {
            if n == 0 || e.w <= 0.0 {
                return;
            }
            let f = (e.x / e.w).clamp(0.0, 0.9999);
            set(s, Some(x.partition_point(|&x| x <= f).saturating_sub(1).min(n - 1)));
        })
        .on_hover_change(move |s: &mut State, inside, _tx| {
            if !inside {
                set(s, None);
            }
        })
}

/// The frosted box a tooltip sits in. It fades in, then follows the pointer
/// with no lag: what it says and where it sits change at once.
pub fn tip(key: &str, w: f32) -> El {
    col()
        .key(format!("{key}/tip"))
        .w(w)
        .px(15.0)
        .py(13.0)
        .radius(14.0)
        .fill(Color::srgba(0x0e0e0ed1))
        .backdrop_blur(14.0)
        .drop_shadow(0.0, 0.0, 44.0, Color::BLACK.alpha(0.9))
        .instant_changes()
        .transition(Transition::opacity())
        .transition_motion(motion::TIP_IN, Anim::INSTANT)
}

/// A tooltip beside column `k`, on whichever side has room.
pub fn place(tip: El, geo: &Geometry, k: usize, w: f32) -> El {
    let fx = geo.center(k) / VW;
    let side = geo.w[k] * VW / 2.0;
    if fx > 0.55 { tip.absolute_frac(fx, 0.0).ml(-w - 14.0 - side) } else { tip.absolute_frac(fx, 0.0).ml(14.0 + side) }
}

/// Dates under the day columns: about ten, evenly spread, or months once the
/// spine runs past four months. Quiet columns carry their own label.
pub fn x_axis(key: &str, geo: &Geometry, dates: &[String]) -> El {
    let mut axis = el().key(format!("{key}/x")).w_full().h(14.0).mt(10.0);
    let day_cols: Vec<(usize, usize)> =
        geo.cols.iter().enumerate().filter_map(|(k, c)| if let Column::Day(i) = c { Some((k, *i)) } else { None }).collect();
    let (Some(&(_, first)), Some(&(_, last))) = (day_cols.first(), day_cols.last()) else { return axis };
    let mut marks: Vec<(usize, String)> = Vec::new();
    if last - first > 120 {
        let mut seen: Option<&str> = None;
        for &(k, i) in &day_cols {
            let month = &dates[i][..7];
            if seen != Some(month) {
                if seen.is_some() {
                    let d = &dates[i];
                    marks.push((k, if &d[5..7] == "01" { d[..4].to_string() } else { format::month(d).to_string() }));
                }
                seen = Some(month);
            }
        }
        let every = marks.len().div_ceil(12).max(1);
        marks = marks.into_iter().enumerate().filter(|(n, _)| n % every == 0).map(|(_, t)| t).collect();
    } else {
        let every = day_cols.len().div_ceil(10).max(1);
        marks = day_cols.iter().step_by(every).map(|&(k, i)| (k, format::short_date(&dates[i]))).collect();
    }
    for (n, (k, label)) in marks.into_iter().enumerate() {
        axis = axis.child(
            text(label)
                .key(format!("{key}/x/{n}"))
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

/// A smooth line through `pts` (Catmull-Rom, as the mockups draw their
/// curves), its control points kept above `floor` so it never dips under
/// the baseline.
pub fn smooth(pts: &[[f32; 2]], floor: f32) -> Path {
    let Some(first) = pts.first() else { return Path::new() };
    smooth_onto(Path::new().move_to(*first), pts, floor)
}

/// [`smooth`] carried on from `path`, which already stands at `pts[0]`.
pub fn smooth_onto(mut path: Path, pts: &[[f32; 2]], floor: f32) -> Path {
    let Some(first) = pts.first() else { return path };
    if pts.len() == 1 {
        return path.line_to([first[0] + 0.01, first[1]]);
    }
    for i in 0..pts.len() - 1 {
        let p0 = pts[i.saturating_sub(1)];
        let (p1, p2) = (pts[i], pts[i + 1]);
        let p3 = pts[(i + 2).min(pts.len() - 1)];
        path = path.cubic_to(
            [p1[0] + (p2[0] - p0[0]) / 6.0, (p1[1] + (p2[1] - p0[1]) / 6.0).min(floor)],
            [p2[0] - (p3[0] - p1[0]) / 6.0, (p2[1] - (p3[1] - p1[1]) / 6.0).min(floor)],
            p2,
        );
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_day_falls_in_a_column() {
        // Days 2 and 3 are active, 4 to 7 folded, 8 active.
        let geo = Geometry::new(vec![Column::Day(2), Column::Day(3), Column::Quiet { first: 4, days: 4 }, Column::Day(8)]);
        for (day, column) in [(0, 0), (2, 0), (3, 1), (4, 2), (7, 2), (8, 3), (12, 3)] {
            assert_eq!(geo.holding(day), Some(column), "day {day}");
        }
        assert_eq!(Geometry::new(Vec::new()).holding(0), None);
    }

    #[test]
    fn whole_steps_drop_their_point_zero() {
        assert_eq!(tick(8e6), "8M");
        assert_eq!(tick(2.5e6), "2.5M");
        assert_eq!(tick(1e9), "1B");
        assert_eq!(tick(6e8), "600M");
    }

    #[test]
    fn the_axis_tops_out_at_the_first_round_step_over_the_peak() {
        // TT1's 600M top for a 599M peak, in 100M steps.
        assert_eq!(Scale::new(599e6), Scale { step: 1e8, top: 6e8 });
        assert_eq!(Scale::new(1.6e6), Scale { step: 5e5, top: 2e6 });
        assert_eq!(Scale::new(2.3e9), Scale { step: 5e8, top: 2.5e9 });
        for max in [3.0, 47.0, 999.0, 1e4, 7.3e7, 4.2e10] {
            let s = Scale::new(max);
            let lines = (s.top / s.step).round() as usize;
            assert!(s.top >= max && (2..=6).contains(&lines), "{max}: {s:?}");
        }
    }
}
