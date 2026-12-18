//! The all-time big 6, seat by seat (TT1's "seats" panel, in the void): a
//! lane per rank, each one joined bar of the runs that held it, oldest on
//! the left and today at the right edge. A handover is a dark seam; one that
//! keeps the seat in the family gets a bead, since the colours would read as
//! one run. The range only zooms the axis: the standings are all time.
//!
//! Hovering a run lights every run of its model and says who it took the
//! seat from and lost it to; a press opens the model's card.

use rune::{Align, Anim, Color, Edge, El, Shape, Transition, canvas, col, el, row, text};
use tt_core::families;
use tt_core::pages::trends::{SeatRun, TrendsPage};

use crate::format;
use crate::motion;
use crate::shell::{dot, figure};
use crate::state::State;
use crate::theme::{self, GUTTER};
use crate::widgets::columns;
use crate::widgets::marks::{self, Tints};

const LANE: f32 = 34.0;
const LANE_GAP: f32 = 10.0;
const RANKS_W: f32 = 34.0;
const HOLDERS_W: f32 = 196.0;
const GAP: f32 = 16.0;
const TIP_W: f32 = 270.0;
/// A run this wide (of the lane) carries its name; this wide, its days.
const NAME_AT: f32 = 0.11;
const DAYS_AT: f32 = 0.042;

/// The time axis the seats and the ridgeline share, as (fraction of the
/// span, label): month starts (the year at January) over a long span,
/// weeks back from today over a short one.
pub fn ticks(page: &TrendsPage) -> Vec<(f32, String)> {
    let span = page.span as i64;
    let mut out = Vec::new();
    if span <= 90 {
        let mut d = span - 1 - 7;
        while d >= 0 {
            out.push((d, format::short_date(&page.date_at(d))));
            d -= 7;
        }
        out.reverse();
    } else {
        for d in 1..span {
            let date = page.date_at(d);
            if date.ends_with("-01") {
                out.push((d, if &date[5..7] == "01" { date[..4].to_string() } else { format::month(&date).to_string() }));
            }
        }
    }
    out.into_iter().map(|(d, t)| (d as f32 / span.max(1) as f32, t)).collect()
}

/// Labels under a plot: the ticks clear of both ends, and `right` (the
/// seats' "today") at the right edge.
pub fn axis(key: &str, ticks: &[(f32, String)], right: Option<El>) -> El {
    let mut axis = el().key(format!("{key}/axis")).w_full().h(14.0);
    for (x, label) in ticks.iter().filter(|(x, _)| (0.03..0.93).contains(x)) {
        axis = axis.child(
            el().absolute_frac(*x, 0.0)
                .child(text(label.clone()).font(theme::MONO_XS).color(theme::axis()).align(Align::Center).w(80.0).ml(-40.0)),
        );
    }
    match right {
        Some(right) => axis.child(el().absolute_frac(1.0, 0.0).child(right.w(120.0).ml(-120.0))),
        None => axis,
    }
}

/// A run's place in the lane, clipped to the window, as fractions.
fn place(run: &SeatRun, span: f32) -> Option<(f32, f32)> {
    let a = (run.start as f32).max(0.0);
    let b = (run.end as f32).min(span);
    (b > a && b > 0.0).then(|| (a / span, (b - a) / span))
}

fn set_seat(s: &mut State, seat: Option<(usize, usize)>) {
    if s.trends.seat != seat {
        s.trends.seat = seat;
    }
}

pub fn view(s: &State, page: &TrendsPage, tints: &Tints) -> El {
    let ui = &s.trends;
    let lit = ui.seat.and_then(|(k, j)| page.seats.get(k)?.runs.get(j)).map(|r| r.model.as_str());
    let ticks = ticks(page);
    let count = |key: &str, v: usize, label: &str| {
        let shown = |x: f64| format!("{}", x.round() as i64);
        row()
            .items_end()
            .gap(6.0)
            .child(figure(format!("{key}/value"), shown(s.counted(key, v as f64)), shown(v as f64), theme::MONO, theme::bright()))
            .child(text(label.to_string()).font(theme::LABEL).color(theme::dim()))
    };
    let header = row()
        .key("seats/head")
        .w_full()
        .justify_between()
        .items_end()
        .child(crate::pages::model_card::heading("all-time big 6 · seats"))
        .child(
            row()
                .gap(24.0)
                .child(count("trends/holders", page.holders, "models have held #1"))
                .child(count("trends/takeovers", page.takeovers, "takeovers of 3 days or more")),
        );

    let ranks = col().w(RANKS_W).children((0..6).map(|k| {
        row().h(LANE).mb(LANE_GAP).items_center().child(text(format!("#{}", k + 1)).font(theme::SEAT_RANK).color(if k == 0 {
            theme::bright()
        } else {
            theme::axis()
        }))
    }));

    let span = page.span.max(1) as f32;
    let mut plot = el().key("seats/plot").grow(1.0).min_w(0.0).on_hover_change(|s: &mut State, inside, _tx| {
        if !inside {
            set_seat(s, None);
        }
    });
    // Gridlines at each tick, fading out at both ends.
    for (x, _) in &ticks {
        plot = plot.child(
            el().absolute_frac(*x, 0.0)
                .mt(-6.0)
                .w(1.0)
                .h(6.0 * (LANE + LANE_GAP) + 2.0)
                .linear_gradient(
                    std::f32::consts::PI,
                    [(0.0, Color::TRANSPARENT), (0.12, Color::WHITE.alpha(0.07)), (0.88, Color::WHITE.alpha(0.07)), (1.0, Color::TRANSPARENT)],
                )
                .inert(),
        );
    }
    let mut lanes = col().w_full();
    for (k, seat) in page.seats.iter().enumerate() {
        lanes = lanes.child(lane(k, &seat.runs, span, tints, lit));
    }
    plot = plot.child(lanes);
    // Today: the right edge, glowing.
    plot = plot.child(
        el().absolute_frac(1.0, 0.0)
            .ml(-1.0)
            .mt(-8.0)
            .w(2.0)
            .h(6.0 * (LANE + LANE_GAP))
            .radius(2.0)
            .linear_gradient(
                std::f32::consts::PI,
                [(0.0, Color::TRANSPARENT), (0.1, Color::WHITE), (0.9, Color::WHITE), (1.0, Color::TRANSPARENT)],
            )
            .drop_shadow(0.0, 0.0, 12.0, Color::WHITE.alpha(0.55))
            .inert(),
    );
    if let Some((k, j)) = ui.seat
        && let Some(runs) = page.seats.get(k).map(|s| &s.runs)
        && let Some(run) = runs.get(j)
        && let Some((l, w)) = place(run, span)
    {
        plot = plot.child(tooltip(k, runs, j, run, l + w / 2.0, tints));
    }

    let holders = col().w(HOLDERS_W).children(page.seats.iter().map(|seat| {
        let mut cell = col().h(LANE).mb(LANE_GAP).justify_center().gap(5.0);
        if let Some(run) = seat.runs.last().filter(|r| r.exited.is_none()) {
            let (family, rank) = tints.of(&run.model);
            let c = theme::family_color(family, rank);
            cell = cell
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(marks::family_fill(dot(6.0, c), family, rank).drop_shadow(0.0, 0.0, 8.0, c))
                        .child(text(run.model.clone()).font(theme::CAPTION).color(theme::family_text(family, rank)).truncate()),
                )
                .child(
                    text(format!("since {} · {}d", format::short_date(&run.entered), run.days))
                        .font(theme::MONO_XS)
                        .color(theme::axis())
                        .pl(14.0),
                );
        }
        cell
    }));

    let today = text("today").font(theme::MONO_XS).color(theme::bright()).text_shadow(0.0, 0.0, 8.0, Color::WHITE.alpha(0.6)).align(Align::End);
    col()
        .key("seats")
        .w_full()
        .px(GUTTER)
        .pt(46.0)
        .child(header)
        .child(row().w_full().mt(22.0).gap(GAP).child(ranks).child(plot).child(holders))
        .child(
            row()
                .w_full()
                .mt(2.0)
                .child(el().w(RANKS_W + GAP))
                .child(axis("seats", &ticks, Some(today)).grow(1.0).min_w(0.0))
                .child(el().w(HOLDERS_W + GAP)),
        )
}

/// One seat's lane: every run that held it, joined into one bar.
fn lane(k: usize, runs: &[SeatRun], span: f32, tints: &Tints, lit: Option<&str>) -> El {
    let mut bar = el().key(format!("seats/lane/{k}/runs")).w_full().h(LANE);
    let mut beads = Vec::new();
    let mut prev: Option<&SeatRun> = None;
    for (j, run) in runs.iter().enumerate() {
        let Some((l, w)) = place(run, span) else {
            continue;
        };
        let (family, rank) = tints.of(&run.model);
        let color = theme::family_color(family, rank);
        let ink = if color.luminance() > 0.45 { Color::BLACK } else { Color::WHITE };
        let first = prev.is_none();
        let open = run.exited.is_none();
        let (left, right) = (if first { 6.0 } else { 0.0 }, if open { 6.0 } else { 0.0 });
        let mut seg = marks::family_fill(row(), family, rank)
            .key(format!("seats/run/{k}/{j}"))
            .absolute_frac(l, 0.0)
            .w_frac(w)
            .min_w(1.0)
            .h(LANE)
            .items_center()
            .corners([left, right, right, left])
            .clip_corners([left, right, right, left])
            .opacity(if lit.is_some_and(|m| m != run.model) { 0.22 } else { 1.0 })
            .opacity_motion(motion::GLIDE)
            .cursor(rune::Cursor::Pointer)
            .role("button");
        if lit == Some(run.model.as_str()) {
            seg = seg.drop_shadow(0.0, 0.0, 14.0, color.alpha(0.6));
        }
        if prev.is_some() {
            seg = seg.child(el().absolute(0.0, 0.0).w(1.0).h(LANE).fill(Color::BLACK.alpha(0.7)));
        }
        let days = || text(format!("{}d", run.days)).font(theme::MONO_XXS).color(ink.alpha(0.85));
        if w >= NAME_AT {
            seg = seg
                .child(text(run.model.clone()).font(theme::SEAT_NAME).color(ink).truncate().ml(10.0).shrink())
                .child(el().grow(1.0))
                .child(days().mr(10.0).ml(8.0));
        } else if w >= DAYS_AT {
            seg = seg.justify_center().child(days());
        }
        if let Some(p) = prev
            && families::family_for(&p.model) == family
            && w > 0.0025
        {
            beads.push(bead(l).opacity(if lit.is_some_and(|m| m != run.model) { 0.22 } else { 1.0 }).opacity_motion(motion::GLIDE));
        }
        let model = run.model.clone();
        seg = seg
            .on_hover_change(move |s: &mut State, inside, _tx| {
                if inside {
                    set_seat(s, Some((k, j)));
                }
            })
            .on_press(move |s: &mut State| {
                s.trends.unhover();
                s.open_card(model.clone());
            });
        bar = bar.child(seg);
        prev = Some(run);
    }
    // Beads ride on the runs, so they sweep in with them.
    let bar = bar.children(beads);
    // The lane's runs sweep in from the left when the page arrives.
    el().key(format!("seats/lane/{k}"))
        .w_full()
        .h(LANE)
        .mb(LANE_GAP)
        .radius(6.0)
        .fill(Color::WHITE.alpha(0.028))
        .child(
            el().w_full()
                .h(LANE)
                .clip_rounded(6.0)
                .child(bar.transition(Transition::move_edge(Edge::Leading)).transition_motion(motion::GROW, Anim::INSTANT).enter_delay(0.04 * k as f32)),
        )
}

/// The bead on a handover that keeps the seat in the family.
fn bead(at: f32) -> El {
    el().absolute_frac(at, 0.5).ml(-5.0).mt(-5.0).inert().child(
        canvas(Shape::new().fill(vec![[5.0, 0.8], [9.2, 5.0], [5.0, 9.2], [0.8, 5.0]], Color::WHITE.alpha(0.85)).view_box(10.0, 10.0))
            .size(10.0, 10.0)
            .drop_shadow(0.0, 0.0, 3.0, Color::BLACK.alpha(0.9)),
    )
}

/// What the hovered run says: its seat, its model, when, and who it took
/// the seat from and lost it to. Under the lane for the top three seats,
/// over it for the rest.
fn tooltip(k: usize, runs: &[SeatRun], j: usize, run: &SeatRun, mid: f32, tints: &Tints) -> El {
    let (family, rank) = tints.of(&run.model);
    let line = |t: String, c: Color| text(t).font(theme::LABEL).color(c);
    let until = run.exited.as_deref().map_or("now".to_string(), format::long_date);
    let held = if run.exited.is_some() { format!("held {} days", run.days) } else { format!("held {} days so far", run.days) };
    let mut tip = columns::tip("seats", TIP_W)
        .child(line(format!("#{} seat", k + 1), theme::dim()))
        .child(text(run.model.clone()).font(theme::SMALL_STAT).color(theme::family_text(family, rank)).mt(5.0).mb(8.0).truncate())
        .child(line(format!("{} → {until}", format::long_date(&run.entered)), theme::text()))
        .child(line(held, theme::figure()).mt(5.0));
    if j > 0 {
        tip = tip.child(line(format!("took it from {}", runs[j - 1].model), theme::figure()).mt(3.0).truncate());
    }
    if let Some(next) = runs.get(j + 1) {
        tip = tip.child(line(format!("lost it to {}", next.model), theme::figure()).mt(3.0).truncate());
    }
    let x = mid.clamp(0.16, 0.84);
    let tip = tip.ml(-TIP_W / 2.0);
    if k < 3 {
        el().absolute_frac(x, 0.0).mt((k + 1) as f32 * (LANE + LANE_GAP) - 2.0).inert().child(tip)
    } else {
        // Over the lane: a box standing on the lane's top edge.
        el().absolute_frac(x, 0.0).mt(k as f32 * (LANE + LANE_GAP) - 200.0 - 6.0).h(200.0).inert().child(col().h(200.0).justify_end().child(tip))
    }
}
