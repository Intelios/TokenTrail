//! Daily tokens as thin glowing lines, one per harness in its brand colour,
//! under one bright total line with a fading wash beneath it. Hovering a day
//! drops a guide, lights a dot on every line and opens a frosted tooltip.

use std::f32::consts::PI;

use rune::{Color, El, LineCap, Path, Shape, Spring, canvas, col, el, row, text};
use tt_core::pages::overview::OverviewPage;

use crate::format;
use crate::shell::dot;
use crate::state::State;
use crate::theme;

/// Plot coordinates: lines are built in this box and stretched to the
/// element, with stroke widths kept in points (`Shape::view_box`).
const VW: f32 = 1000.0;
const VH: f32 = 260.0;
const TOP_PAD: f32 = 34.0;
const BOTTOM_PAD: f32 = 12.0;
/// The most harness lines drawn; the rest still count in the total.
pub const MAX_LINES: usize = 6;

/// The guide, dots and tooltip glide between days rather than jump.
const HOVER_SPRING: Spring = Spring::new(0.18, 0.0);

pub fn view(page: &OverviewPage, hover: Option<usize>) -> El {
    let n = page.days.len();
    let max = page.days.iter().map(|d| d.total).max().unwrap_or(0).max(1) as f32;
    let x = |i: usize| if n <= 1 { VW / 2.0 } else { i as f32 / (n - 1) as f32 * VW };
    let y = |v: i64| VH - BOTTOM_PAD - (v as f32 / max) * (VH - TOP_PAD - BOTTOM_PAD);
    let series = |values: &mut dyn Iterator<Item = i64>| -> Vec<[f32; 2]> {
        values.enumerate().map(|(i, v)| [x(i), y(v)]).collect()
    };

    let total_pts = series(&mut page.days.iter().map(|d| d.total));
    let lines = page.sources.len().min(MAX_LINES);

    let layer = |key: String, shape: Shape| canvas(shape.view_box(VW, VH)).key(key).absolute(0.0, 0.0).w_full().h(VH);

    let mut plot = el().key("chart/plot").w_full().h(VH);

    // The wash under the total: white at 20 % fading to nothing.
    let mut area = smooth(&total_pts);
    if let (Some(first), Some(last)) = (total_pts.first(), total_pts.last()) {
        area = area.line_to([last[0], VH]).line_to([first[0], VH]).close();
    }
    plot = plot.child(
        layer("chart/area".into(), Shape::new().fill_path(&area, Color::WHITE.alpha(0.2)))
            .mask_linear(PI, [(0.0, 1.0), (1.0, 0.0)]),
    );

    // Harness lines under the total, largest last so it sits on top of them.
    for j in (0..lines).rev() {
        let src = &page.sources[j];
        let color = theme::source_color(&src.source);
        let pts = series(&mut page.days.iter().map(|d| d.by_source[j]));
        let width = if j == 0 { 1.6 } else if j == 1 { 1.5 } else { 1.4 };
        plot = plot.child(theme::glow(
            layer(
                format!("chart/line/{}", src.source),
                Shape::new().stroke_path(&smooth(&pts), width, LineCap::Round, color.alpha(0.92)),
            ),
            color.alpha(0.85),
            8.0,
        ));
    }
    plot = plot.child(theme::glow(
        layer("chart/total".into(), Shape::new().stroke_path(&smooth(&total_pts), 2.0, LineCap::Round, Color::WHITE)),
        Color::WHITE.alpha(0.75),
        8.0,
    ));

    // The latest day ends the line in a lit dot, whole and never faded.
    if let Some(last) = total_pts.last()
        && hover != Some(n - 1)
    {
        plot = plot.child(
            theme::glow(dot(7.0, Color::WHITE), Color::WHITE, 12.0)
                .key("chart/now")
                .absolute_frac(last[0] / VW, last[1] / VH)
                .ml(-3.5)
                .mt(-3.5),
        );
    }

    // Hover: a guide, a dot on each line, the tooltip.
    if let Some(i) = hover.filter(|&i| i < n) {
        let fx = x(i) / VW;
        plot = plot.child(
            el().key("chart/guide")
                .absolute_frac(fx, 0.0)
                .w(1.0)
                .h(VH)
                .linear_gradient(
                    PI,
                    [(0.0, Color::TRANSPARENT), (0.3, Color::WHITE.alpha(0.55)), (1.0, Color::WHITE.alpha(0.08))],
                )
                .motion(HOVER_SPRING),
        );
        let day = &page.days[i];
        let mut dots: Vec<(String, Color, i64)> = (0..lines)
            .map(|j| (page.sources[j].source.clone(), theme::source_color(&page.sources[j].source), day.by_source[j]))
            .collect();
        dots.push(("total".into(), Color::WHITE, day.total));
        for (key, color, v) in &dots {
            plot = plot.child(
                theme::glow(dot(8.0, *color), *color, 12.0)
                    .key(format!("chart/dot/{key}"))
                    .absolute_frac(fx, y(*v) / VH)
                    .ml(-4.0)
                    .mt(-4.0)
                    .motion(HOVER_SPRING),
            );
        }
        plot = plot.child(tooltip(page, i, fx, lines));
    }

    // The pointer layer: which day is under it.
    plot = plot.child(
        el().key("chart/hover")
            .absolute(0.0, 0.0)
            .w_full()
            .h(VH)
            .on_pointer_move_local(move |s: &mut State, e, _tx| {
                if n == 0 || e.w <= 0.0 {
                    return;
                }
                let i = ((e.x / e.w).clamp(0.0, 1.0) * (n.max(2) - 1) as f32).round() as usize;
                let i = i.min(n - 1);
                if s.hover != Some(i) {
                    s.hover = Some(i);
                }
            })
            .on_hover_change(|s: &mut State, inside, _tx| {
                if !inside {
                    s.hover = None;
                }
            }),
    );

    col()
        .key("chart")
        .w_full()
        .h(300.0)
        .mt(20.0)
        // The past runs in from the window's edge, fading; the latest days
        // end at the gutter, whole, where the eye looks for them.
        .pr(crate::theme::GUTTER)
        .mask_linear(PI / 2.0, [(0.0, 0.0), (0.07, 1.0), (1.0, 1.0)])
        .child(plot)
        .child(axis(page, &x))
}

fn tooltip(page: &OverviewPage, i: usize, fx: f32, lines: usize) -> El {
    let day = &page.days[i];
    let mut rows = col().gap(7.0);
    for j in 0..lines {
        let src = &page.sources[j];
        let color = theme::source_color(&src.source);
        rows = rows.child(
            row()
                .key(format!("tip/{}", src.source))
                .items_center()
                .gap(10.0)
                .child(theme::glow(dot(6.0, color), color, 8.0))
                .child(text(theme::source_label(&src.source)).font(theme::LABEL).color(theme::soft()).grow(1.0))
                .child(text(format::tokens_exact(day.by_source[j])).font(theme::MONO_SM).color(theme::text())),
        );
    }
    const W: f32 = 210.0;
    let tip = col()
        .key("chart/tip")
        .w(W)
        .padding(17.0)
        .radius(16.0)
        .fill(Color::srgba(0x0e0e0ec7))
        .backdrop_blur(14.0)
        .drop_shadow(0.0, 0.0, 60.0, Color::BLACK.alpha(0.9))
        .motion(HOVER_SPRING)
        .child(text(format::day_label(&day.date)).font(theme::LABEL).color(theme::dim()))
        .child(text(format::tokens_exact(day.total)).font(theme::TIP_NUM).color(theme::bright()).mt(6.0).mb(12.0))
        .child(rows);
    // Beside the guide, on whichever side has room.
    if fx < 0.6 { tip.absolute_frac(fx, 0.0).ml(18.0).mt(18.0) } else { tip.absolute_frac(fx, 0.0).ml(-W - 18.0).mt(18.0) }
}

/// Five evenly spread dates under the plot.
fn axis(page: &OverviewPage, x: &dyn Fn(usize) -> f32) -> El {
    let n = page.days.len();
    let mut axis = el().key("chart/axis").w_full().h(20.0).mt(12.0);
    if n < 2 {
        return axis;
    }
    let long = n > 120;
    for k in 0..5 {
        let i = ((0.1 + 0.2 * k as f32) * (n - 1) as f32).round() as usize;
        let label = format::axis_label(&page.days[i].date, long && k == 0);
        axis = axis.child(
            text(label)
                .font(theme::MONO_XS)
                .color(theme::axis())
                .key(format!("chart/tick/{k}"))
                .absolute_frac(x(i) / VW, 0.0)
                .w(80.0)
                .ml(-40.0)
                .align(rune::Align::Center),
        );
    }
    axis
}

/// A smooth line through `pts` that never overshoots its neighbours
/// (monotone cubic, Fritsch–Carlson), so a quiet day never dips below zero.
fn smooth(pts: &[[f32; 2]]) -> Path {
    let mut path = Path::new();
    let Some(first) = pts.first() else { return path };
    path = path.move_to(*first);
    let n = pts.len();
    if n == 1 {
        return path.line_to([first[0] + 0.01, first[1]]);
    }
    let d: Vec<f32> = pts
        .windows(2)
        .map(|w| {
            let dx = w[1][0] - w[0][0];
            if dx.abs() < f32::EPSILON { 0.0 } else { (w[1][1] - w[0][1]) / dx }
        })
        .collect();
    let mut m = vec![0.0f32; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for i in 1..n - 1 {
        m[i] = if d[i - 1] * d[i] <= 0.0 { 0.0 } else { (d[i - 1] + d[i]) / 2.0 };
    }
    for i in 0..n - 1 {
        if d[i] == 0.0 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
            continue;
        }
        let (a, b) = (m[i] / d[i], m[i + 1] / d[i]);
        let h = a * a + b * b;
        if h > 9.0 {
            let t = 3.0 / h.sqrt();
            m[i] = t * a * d[i];
            m[i + 1] = t * b * d[i];
        }
    }
    for i in 0..n - 1 {
        let (p0, p1) = (pts[i], pts[i + 1]);
        let dx = (p1[0] - p0[0]) / 3.0;
        path = path.cubic_to([p0[0] + dx, p0[1] + m[i] * dx], [p1[0] - dx, p1[1] - m[i + 1] * dx], p1);
    }
    path
}
