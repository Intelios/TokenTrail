//! The Compare race: paired measured days, or two running totals, on the same
//! folded calendar as TT1's daily columns. Bars grow from the baseline; the
//! second model is outlined so two models from one family still read apart.

use rune::{Align, Color, Edge, El, LineCap, Path, Shape, StrokeStyle, Transition, canvas, col, el, row, text};
use tt_core::pages::compare::{Race, RaceColumn};
use tt_core::pages::Column;

use crate::format;
use crate::motion;
use crate::state::{RaceMode, State};
use crate::theme;
use crate::widgets::columns::{self, Geometry, Scale, VW};

fn dense_dates(race: &Race) -> Vec<String> {
    let Some(first) = race.columns.iter().find_map(|c| match c {
        RaceColumn::Day { date, .. } => Some(date.as_str()),
        RaceColumn::Quiet { .. } => None,
    }) else {
        return Vec::new();
    };
    let Ok(mut d) = first.parse::<jiff::civil::Date>() else { return Vec::new() };
    let total: usize = race
        .columns
        .iter()
        .map(|c| match c {
            RaceColumn::Day { .. } => 1,
            RaceColumn::Quiet { days, .. } => *days,
        })
        .sum();
    let mut out = Vec::with_capacity(total);
    for _ in 0..total {
        out.push(d.to_string());
        d = d.tomorrow().unwrap_or(d);
    }
    out
}

fn geometry(race: &Race) -> Geometry {
    let mut cols = Vec::new();
    let mut at = 0usize;
    for c in &race.columns {
        match c {
            RaceColumn::Day { .. } => {
                cols.push(Column::Day(at));
                at += 1;
            }
            RaceColumn::Quiet { days, .. } => {
                cols.push(Column::Quiet { first: at, days: *days });
                at += *days;
            }
        }
    }
    Geometry::new(cols)
}

fn max_value(race: &Race, mode: RaceMode) -> f64 {
    race.columns
        .iter()
        .map(|c| match (c, mode) {
            (RaceColumn::Day { first, second, .. }, RaceMode::Daily) => (*first).max(*second) as f64,
            (RaceColumn::Day { running_first, running_second, .. }, RaceMode::Running)
            | (RaceColumn::Quiet { running_first, running_second, .. }, RaceMode::Running) => {
                (*running_first).max(*running_second) as f64
            }
            (RaceColumn::Quiet { .. }, RaceMode::Daily) => 0.0,
        })
        .fold(0.0, f64::max)
}

fn bar(x: f32, w: f32, h_total: f32, value: i64, scale: &Scale, look: (Color, bool), key: String) -> Option<El> {
    let (color, outlined) = look;
    if value <= 0 {
        return None;
    }
    let bh = (h_total - scale.y(value as f64, h_total)).max(1.5);
    let bar = el()
        .key(key.clone())
        .w_full()
        .min_w(1.0)
        .h(bh)
        .corners([2.5, 2.5, 0.0, 0.0])
        .fill(if outlined { color.alpha(0.13) } else { color })
        .border(if outlined { 1.0 } else { 0.0 }, color)
        .transition(Transition::move_edge(Edge::Bottom))
        .transition_motion(motion::GROW, rune::Anim::INSTANT);
    Some(
        col()
            .key(format!("compare/bar/slot/{key}"))
            .absolute_frac(x, 0.0)
            .w_frac(w)
            .h(h_total)
            .justify_end()
            .items_center()
            .child(bar),
    )
}

fn daily_bars(race: &Race, geo: &Geometry, scale: &Scale, colors: [Color; 2], h: f32) -> Vec<El> {
    let mut out = Vec::new();
    for (side, color) in colors.into_iter().enumerate() {
        let mut layer = el()
            .key(format!("compare/bars/{side}"))
            .absolute(0.0, 0.0)
            .w_full()
            .h(h)
            .clip_y();
        for (k, c) in geo.cols.iter().enumerate() {
            let Column::Day(i) = *c else { continue };
            let RaceColumn::Day { date, first, second, .. } = &race.columns[k] else { continue };
            let bar_w = (geo.w[k] * 0.72 / 2.0).max(0.002);
            let center = geo.x[k] + geo.w[k] / 2.0;
            let (x, value) = if side == 0 {
                (center - bar_w - 0.0015, *first)
            } else {
                (center + 0.0015, *second)
            };
            if let Some(b) = bar(
                x,
                bar_w,
                h,
                value,
                scale,
                (color, side == 1),
                format!("compare/bar/{side}/{date}/{i}"),
            ) {
                layer = layer.child(b);
            }
        }
        out.push(theme::glow(layer, color.alpha(if side == 0 { 0.36 } else { 0.22 }), 6.0));
    }
    out
}

fn running_lines(race: &Race, geo: &Geometry, scale: &Scale, colors: [Color; 2], h: f32) -> Vec<El> {
    let mut out = Vec::new();
    for (side, color) in colors.into_iter().enumerate() {
        let mut path = Path::new();
        let mut any = false;
        for (k, c) in geo.cols.iter().enumerate() {
            let v = match (&race.columns[k], c) {
                (RaceColumn::Day { running_first, running_second, .. }, _)
                | (RaceColumn::Quiet { running_first, running_second, .. }, _) => {
                    if side == 0 { *running_first } else { *running_second }
                }
            };
            let x = geo.center(k);
            let y = scale.y(v as f64, h);
            path = if any { path.line_to([x, y]) } else { path.move_to([x, y]) };
            any = true;
        }
        if !any {
            continue;
        }
        let layer = |key: &str, shape: Shape| {
            canvas(shape.view_box(VW, h))
                .key(format!("compare/run/{side}/{key}"))
                .absolute(0.0, 0.0)
                .w_full()
                .h(h)
        };
        let width = if side == 0 { 2.4 } else { 1.8 };
        let alpha = if side == 0 { 1.0 } else { 0.8 };
        let glow = theme::glow(
            layer("glow", Shape::new().stroke_path(&path, width + 3.0, LineCap::Round, color.alpha(0.18))),
            color,
            6.0,
        );
        let line = if side == 1 {
            let style = StrokeStyle::new().with_cap(LineCap::Round).with_dash_array([5.0, 4.0]);
            Shape::new().stroke_path_styled(&path, width, &style, color.alpha(alpha))
        } else {
            Shape::new().stroke_path(&path, width, LineCap::Round, color.alpha(alpha))
        };
        out.push(glow);
        out.push(layer("line", line));
    }
    out
}

fn tooltip(race: &Race, names: [&str; 2], colors: [Color; 2], geo: &Geometry, dates: &[String], mode: RaceMode, k: usize) -> El {
    let w = 212.0;
    let tip = columns::tip("compare", w);
    let line = |name: &str, value: i64, color: Color, outlined: bool| {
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
            .child(text(format::tokens(value)).font(theme::MONO_SM).color(theme::bright()))
    };
    let tip = match &race.columns[k] {
        RaceColumn::Quiet { days, running_first, running_second } => {
            let first = geo.last_day(k).saturating_sub(days.saturating_sub(1));
            let a = dates.get(first).cloned().unwrap_or_default();
            let b = dates.get(geo.last_day(k)).cloned().unwrap_or_default();
            let mut t = tip
                .child(text(format!("{} – {}", format::short_date(&a), format::short_date(&b))).font(theme::LABEL).color(theme::dim()))
                .child(
                    text(format!("{days} quiet {}", if *days == 1 { "day" } else { "days" }))
                        .font(theme::SMALL_STAT)
                        .color(theme::bright())
                        .mt(5.0)
                        .mb(9.0),
                );
            if mode == RaceMode::Running {
                t = t
                    .child(line(names[0], *running_first, colors[0], false).mb(4.0))
                    .child(line(names[1], *running_second, colors[1], true))
            } else {
                t = t.child(text("no usage").font(theme::LABEL).color(theme::soft()));
            }
            t
        }
        RaceColumn::Day { date, first, second, running_first, running_second } => {
            let (a, b) = if mode == RaceMode::Daily { (*first, *second) } else { (*running_first, *running_second) };
            tip.child(text(format::day_label(date)).font(theme::LABEL).color(theme::dim()))
                .child(
                    text(format!("{} tokens", format::tokens_exact(a.max(b))))
                        .font(theme::SMALL_STAT)
                        .color(theme::bright())
                        .mt(5.0)
                        .mb(9.0),
                )
                .child(line(names[0], a, colors[0], false).mb(4.0))
                .child(line(names[1], b, colors[1], true))
        }
    };
    columns::place(tip, geo, k, w)
}

pub fn view(
    race: &Race,
    names: [&str; 2],
    colors: [Color; 2],
    mode: RaceMode,
    hover: Option<usize>,
    height: f32,
) -> El {
    let h = height.max(160.0);
    let geo = geometry(race);
    if geo.cols.is_empty() {
        return col()
            .key("compare/chart")
            .w_full()
            .h(h)
            .mt(18.0)
            .center()
            .child(text("no measured usage in this range").font(theme::LABEL).color(theme::dim()));
    }
    let dates = dense_dates(race);
    let scale = Scale::new(max_value(race, mode));
    let hover = hover.filter(|&k| k < geo.cols.len());

    let mut plot = el().key("compare/plot").w_full().h(h).child(columns::grid("compare", &scale, h));
    if let Some(k) = hover {
        plot = plot.child(columns::band("compare", &geo, h, k));
    }
    plot = plot.children(columns::quiet("compare", &geo, h, &dates));
    match mode {
        RaceMode::Daily => plot = plot.children(daily_bars(race, &geo, &scale, colors, h)),
        RaceMode::Running => plot = plot.children(running_lines(race, &geo, &scale, colors, h)),
    }
    if let Some(k) = hover {
        plot = plot.child(tooltip(race, names, colors, &geo, &dates, mode, k));
    }
    plot = plot.child(columns::pointer("compare", &geo, h, set_hover));

    row()
        .key("compare/chart")
        .w_full()
        .gap(12.0)
        .mt(18.0)
        .child(columns::ticks("compare", &scale, h, theme::axis(), Align::End))
        .child(col().grow(1.0).min_w(0.0).child(plot).child(columns::x_axis("compare", &geo, &dates)))
}

fn set_hover(s: &mut State, k: Option<usize>) {
    if s.compare.hover != k {
        s.compare.hover = k;
    }
}
