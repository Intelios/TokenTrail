//! Share over time as a ridgeline: one line per model (or harness), its
//! share of the tokens in a rolling window, each in its own row, beside its
//! name and its share. The busiest eleven are named, the rest share one
//! "N more" line, so every point's shares add up to the whole.
//!
//! Hovering reads one moment across every line: a cursor with its date, a
//! dot on each line and each share in the column on the right.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rune::{Align, Anim, Color, Cursor, El, LineCap, Path, Shape, ShapeGradient, Transition, canvas, col, el, row, text};
use tt_core::pages::trends::{RidgeRow, TrendsPage};

use crate::format;
use crate::motion;
use crate::shell::{dot, nav_word};
use crate::state::{RidgeMode, RidgeOrder, State};
use crate::theme::{self, GUTTER};
use crate::widgets::columns::{self, VW};
use crate::widgets::marks::Tints;
use crate::widgets::seats;

const ROW: f32 = 34.0;
/// The biggest share stands just under a row tall, so every line stays in
/// its own row. (The mockup rose 2.7 rows; on real data a dominant model's
/// ridge then sat in the rows of the models above it and hid their lines.)
const PEAK: f32 = ROW - 4.0;
/// Each line's canvas: its peak and a little room for the stroke.
const AREA: f32 = PEAK + 8.0;
/// Room above the first row for the date chip.
const TOP: f32 = 26.0;
/// The names column, its share right beside each name.
const NAMES_W: f32 = 268.0;
const VALUE_W: f32 = 52.0;
const CHIP_W: f32 = 110.0;
/// A share under this is no line at all.
const FLOOR: f32 = 0.004;

/// One line as drawn.
struct Line<'a> {
    row: &'a RidgeRow,
    label: String,
    color: Color,
    text: Color,
    /// A model, whose name opens its card.
    model: bool,
}

fn lines<'a>(page: &'a TrendsPage, mode: RidgeMode, order: RidgeOrder, tints: &Tints) -> Vec<Line<'a>> {
    let rows = match mode {
        RidgeMode::Models => &page.ridge.models,
        RidgeMode::Harnesses => &page.ridge.harnesses,
    };
    let mut named: Vec<&RidgeRow> = rows.iter().filter(|r| r.more == 0).collect();
    if order == RidgeOrder::Debut {
        named.sort_by(|a, b| a.debut.cmp(&b.debut).then(b.tokens.cmp(&a.tokens)));
    }
    let mut out: Vec<Line> = named
        .into_iter()
        .map(|r| match mode {
            RidgeMode::Models => Line { row: r, label: r.name.clone(), color: tints.color(&r.name), text: tints.text(&r.name), model: true },
            RidgeMode::Harnesses => Line {
                row: r,
                label: theme::source_label(&r.name).to_string(),
                color: theme::source_color(&r.name),
                text: theme::source_text(&r.name),
                model: false,
            },
        })
        .collect();
    if let Some(r) = rows.iter().find(|r| r.more > 0) {
        let what = match (mode, r.more) {
            (RidgeMode::Models, 1) => "model",
            (RidgeMode::Models, _) => "models",
            (RidgeMode::Harnesses, 1) => "harness",
            (RidgeMode::Harnesses, _) => "harnesses",
        };
        out.push(Line { row: r, label: format!("{} more {what}", r.more), color: Color::srgb(0x8a8a8a), text: theme::figure(), model: false });
    }
    out
}

fn set_ridge(s: &mut State, j: Option<usize>) {
    if s.trends.ridge != j {
        s.trends.ridge = j;
    }
}

/// A share as the value column gives it: "–" when it rounds to nothing.
fn share(s: f32) -> String {
    if s < 0.005 {
        "–".into()
    } else if s < 0.1 {
        format!("{:.1}%", s * 100.0)
    } else {
        format!("{:.0}%", s * 100.0)
    }
}

pub fn view(s: &State, page: &TrendsPage, tints: &Tints) -> El {
    let ui = &s.trends;
    let switch = |key: &str, label: &str, on: bool, pick: fn(&mut State)| {
        nav_word(format!("ridge/{key}"), label, on, theme::NAV_SM, move |s: &mut State, _tx: &mut rune::Tx| {
            pick(s);
            s.trends.ridge = None;
        })
    };
    let header = row()
        .key("ridge/head")
        .w_full()
        .justify_between()
        .items_center()
        .child(crate::pages::model_card::heading("share over time"))
        .child(
            row()
                .gap(36.0)
                .child(
                    row()
                        .gap(10.0)
                        .child(switch("models", "models", ui.mode == RidgeMode::Models, |s| s.trends.mode = RidgeMode::Models))
                        .child(switch("harnesses", "harnesses", ui.mode == RidgeMode::Harnesses, |s| s.trends.mode = RidgeMode::Harnesses)),
                )
                .child(
                    row()
                        .gap(10.0)
                        .child(switch("debut", "by debut", ui.order == RidgeOrder::Debut, |s| s.trends.order = RidgeOrder::Debut))
                        .child(switch("tokens", "by tokens", ui.order == RidgeOrder::Tokens, |s| s.trends.order = RidgeOrder::Tokens)),
                ),
        );
    let section = col().key("ridge").w_full().px(GUTTER).pt(56.0).child(header);
    let samples = &page.ridge.samples;
    if samples.is_empty() {
        return section.child(text("no usage in this range").font(theme::LABEL).color(theme::dim()).mt(24.0));
    }

    let lines = lines(page, ui.mode, ui.order, tints);
    let span = page.span.max(1) as f32;
    let xs: Vec<f32> = samples.iter().map(|&d| (d as f32 + 0.5) / span).collect();
    let max = lines.iter().flat_map(|l| l.row.shares.iter().copied()).fold(0.001f32, f32::max);
    let hover = ui.ridge.filter(|&j| j < samples.len());
    let at = hover.unwrap_or(samples.len() - 1);
    let tall = TOP + lines.len() as f32 * ROW;

    // Each name with its share right beside it, in its colour, so a figure
    // never has to be traced across the chart to its line.
    let names = col().w(NAMES_W).pr(18.0).children(lines.iter().map(|l| {
        let v = l.row.shares[at];
        let value = text(share(v)).font(theme::MONO_CELL).color(if v >= 0.005 { l.text } else { Color::srgb(0x5a5a5a) }).align(Align::End).w(VALUE_W);
        let name = row()
            .items_center()
            .gap(8.0)
            .min_w(0.0)
            .shrink()
            .child(dot(6.0, l.color).drop_shadow(0.0, 0.0, 8.0, l.color).shrink_by(0.0))
            .child(text(l.label.clone()).font(theme::CAPTION).color(l.text).truncate());
        let name = if l.model {
            let model = l.row.name.clone();
            name.key(format!("ridge/name/{model}")).cursor(Cursor::Pointer).role("button").hover_brightness(1.4).on_press(move |s: &mut State| {
                s.trends.unhover();
                s.open_card(model.clone());
            })
        } else {
            name
        };
        row().key(format!("ridge/row/{}", l.label)).h(ROW).items_end().pb(3.0).gap(10.0).child(name).child(el().grow(1.0)).child(value)
    }));

    let mut plot = el().key("ridge/plot").grow(1.0).min_w(0.0).h(lines.len() as f32 * ROW).child(paths(&lines, &xs, &runs(samples, page.ridge.step), max));
    if let Some(j) = hover {
        let x = xs[j];
        plot = plot.child(
            el().absolute_frac(x, 0.0)
                .mt(-TOP)
                .w(1.0)
                .h(tall)
                .linear_gradient(
                    std::f32::consts::PI,
                    [(0.0, Color::TRANSPARENT), (0.08, Color::WHITE.alpha(0.5)), (0.96, Color::WHITE.alpha(0.5)), (1.0, Color::TRANSPARENT)],
                )
                .inert(),
        );
        for (r, l) in lines.iter().enumerate() {
            let v = l.row.shares[j];
            if v > FLOOR {
                let y = r as f32 * ROW + ROW - v / max * PEAK;
                plot = plot.child(
                    el().key(format!("ridge/dot/{r}"))
                        .absolute_frac(x, 0.0)
                        .ml(-4.0)
                        .mt(y - 4.0)
                        .size(8.0, 8.0)
                        .radius(4.0)
                        .fill(Color::WHITE)
                        .border(2.0, l.color)
                        .drop_shadow(0.0, 0.0, 10.0, l.color)
                        .inert(),
                );
            }
        }
        let shift = if x > 0.85 { -CHIP_W } else if x < 0.15 { 0.0 } else { -CHIP_W / 2.0 };
        plot = plot.child(
            el().key("ridge/chip")
                .absolute_frac(x, 0.0)
                .mt(-TOP)
                .ml(shift)
                .w(CHIP_W)
                .inert()
                .child(
                    text(format::long_date(&page.date_at(samples[j] as i64)))
                        .font(theme::MONO_XS)
                        .color(theme::bright())
                        .align(Align::Center)
                        .w_full()
                        .py(4.0)
                        .radius(7.0)
                        .fill(Color::srgba(0x0e0e0ed9)),
                ),
        );
    }
    plot = plot.child(pointer(xs, tall));

    let now = match hover {
        Some(j) => text(format::short_date(&page.date_at(samples[j] as i64))).font(theme::MONO_XS).color(theme::bright()),
        None => text("now").font(theme::MONO_XS).color(theme::axis()),
    };
    section
        .child(row().key("ridge/rows").w_full().mt(8.0).pt(TOP).child(names).child(plot))
        .child(
            row()
                .w_full()
                .mt(12.0)
                // What the shares are of: now, or the moment hovered.
                .child(row().w(NAMES_W).pr(18.0).justify_end().child(now.align(Align::End).w(VALUE_W)))
                .child(seats::axis("ridge", &seats::ticks(page), None).grow(1.0).min_w(0.0)),
        )
}

/// The samples in unbroken runs, as index ranges: a quiet stretch with no
/// sample at all breaks every line rather than being bridged.
fn runs(samples: &[u32], step: u32) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    for j in 1..=samples.len() {
        if j == samples.len() || samples[j] - samples[j - 1] > step.max(1) {
            out.push((from, j - 1));
            from = j;
        }
    }
    out
}

/// Every line's area and stroke, built once per data: hovering never
/// rebuilds them. Each line keeps to its own row.
fn paths(lines: &[Line], xs: &[f32], runs: &[(usize, usize)], max: f32) -> El {
    let mut version = DefaultHasher::new();
    (max.to_bits(), xs.len(), runs).hash(&mut version);
    for x in xs {
        x.to_bits().hash(&mut version);
    }
    for l in lines {
        (&l.label, [l.color.r, l.color.g, l.color.b, l.color.a].map(f32::to_bits)).hash(&mut version);
        for v in &l.row.shares {
            v.to_bits().hash(&mut version);
        }
    }
    rune::memo("ridge/paths", version.finish(), || {
        let mut stack = el().absolute(0.0, 0.0).w_full().h(lines.len() as f32 * ROW);
        for (r, l) in lines.iter().enumerate() {
            let shares = &l.row.shares;
            let (mut fill, mut stroke) = (Shape::new(), Shape::new());
            let mut drawn = false;
            for &(from, to) in runs {
                let part = &shares[from..=to];
                let (Some(a), Some(b)) = (part.iter().position(|&v| v > FLOOR), part.iter().rposition(|&v| v > FLOOR)) else {
                    continue;
                };
                let (a, b) = (from + a.saturating_sub(1), from + (b + 1).min(part.len() - 1));
                let mut pts: Vec<[f32; 2]> = (a..=b).map(|j| [xs[j] * VW, AREA - shares[j] / max * PEAK]).collect();
                // A line that picks up after a quiet stretch rises out of
                // the floor over one sample's width, and one that stops
                // before it falls back, instead of a sheer wall.
                if a == from && from > 0 && shares[a] > FLOOR {
                    pts.insert(0, [(xs[a] - (xs[a + 1.min(to - a)] - xs[a]).max(0.004)) * VW, AREA]);
                }
                if b == to && to + 1 < xs.len() && shares[b] > FLOOR {
                    pts.push([(xs[b] + (xs[b] - xs[b.saturating_sub(1).max(from)]).max(0.004)) * VW, AREA]);
                }
                let first = pts[0];
                let last = pts[pts.len() - 1];
                let area = columns::smooth_onto(Path::new().move_to([first[0], AREA]).line_to(first), &pts, AREA).line_to([last[0], AREA]).close();
                fill = fill
                    .fill_path(&area, Color::BLACK)
                    .fill_path_gradient(&area, ShapeGradient::vertical(l.color.alpha(0.62), l.color.alpha(0.05)));
                stroke = stroke.stroke_path(&columns::smooth(&pts, AREA), 1.6, LineCap::Round, l.color);
                drawn = true;
            }
            if !drawn {
                continue;
            }
            let layer = |shape: Shape| canvas(shape.view_box(VW, AREA)).absolute(0.0, r as f32 * ROW + ROW - AREA).w_full().h(AREA);
            stack = stack.child(
                el().key(format!("ridge/line/{}", l.label))
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h(lines.len() as f32 * ROW)
                    .child(layer(fill))
                    .child(theme::glow(layer(stroke), l.color.alpha(0.8), 4.0))
                    .transition(Transition::opacity())
                    .transition_motion(motion::RISE, Anim::INSTANT)
                    .enter_delay(0.03 * r as f32),
            );
        }
        stack
    })
}

/// The layer that reads which sample is under the pointer.
fn pointer(xs: Vec<f32>, tall: f32) -> El {
    let n = xs.len();
    el().key("ridge/hover")
        .absolute(0.0, 0.0)
        .mt(-TOP)
        .w_full()
        .h(tall)
        .on_pointer_move_local(move |s: &mut State, e, _tx| {
            if n == 0 || e.w <= 0.0 {
                return;
            }
            let f = e.x / e.w;
            // The nearest sample: past the midpoint to the next, it is the next.
            let j = xs.partition_point(|&x| x < f).min(n - 1);
            let j = if j > 0 && (f - xs[j - 1]) < (xs[j] - f) { j - 1 } else { j };
            set_ridge(s, Some(j));
        })
        .on_hover_change(|s: &mut State, inside, _tx| {
            if !inside {
                set_ridge(s, None);
            }
        })
}
