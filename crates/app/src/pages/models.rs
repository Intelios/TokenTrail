//! Models: who led the range and by how much, the top six, the leaderboard's
//! moves, then every model in one table that sorts by the page's measure,
//! filters as you type and keeps its column header pinned once it reaches the
//! top. A row (or a bar, or a leaderboard line) opens that model's card. The
//! whole page narrows to models with open or closed weights, as if only those
//! had been used.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rune::{Align, Color, Cursor, Cx, El, GridTrack, col, row, text, text_input};
use tt_core::pages::models::{ModelRow, ModelsPage};
use tt_core::pages::overview::Range;
use tt_core::weights::Weights;

use crate::format;
use crate::pages::overview::waiting;
use crate::shell::{nav_word, rise};
use crate::state::{MODEL_RANGES, Measure, State};
use crate::theme::{self, GUTTER};
use crate::aurora::Palette;
use crate::widgets::marks::{self, Tints};
use crate::widgets::share_bars::{self, Bar};
use crate::widgets::{feed, glyphs, logos, sparkline};


/// The window width from which the page's upper half is set at full size.
const ROOMY: f32 = 1180.0;

/// The weights switch, in order: every model, then each kind.
const SHOWS: [Option<Weights>; 3] = [None, Some(Weights::Open), Some(Weights::Closed)];

fn show_label(show: Option<Weights>) -> &'static str {
    match show {
        None => "all",
        Some(Weights::Open) => "open",
        Some(Weights::Closed) => "closed",
    }
}

/// "models", "open models".
fn models_label(show: Option<Weights>) -> String {
    if show.is_none() { "models".into() } else { format!("{} models", show_label(show)) }
}

pub fn range_text(r: Range) -> &'static str {
    match r {
        Range::D7 => "last 7 days",
        Range::D30 => "last 30 days",
        Range::D90 => "last 90 days",
        Range::Y1 => "last year",
        Range::All => "all time",
    }
}

pub fn value(r: &ModelRow, m: Measure) -> f64 {
    match m {
        Measure::Tokens => r.tokens as f64,
        Measure::Cost => r.cost_usd.unwrap_or(0.0),
        Measure::Calls => r.calls as f64,
    }
}

/// The exact figure a hovered bar gives: two decimals of tokens, cents,
/// every call.
pub fn show_exact(v: f64, m: Measure) -> String {
    match m {
        Measure::Tokens => format!("{} tokens", format::tokens_exact(v as i64)),
        Measure::Cost => format!("{} est.", format::cost_exact(v)),
        Measure::Calls => format!("{} calls", format::grouped(v as i64)),
    }
}

/// The figures that count when the list arrives or its measure switches, by
/// key: its two stats and every model under the measure (any of them can be
/// in the top six next).
pub fn figures(page: &ModelsPage, m: Measure, show: Option<Weights>) -> Vec<(String, f64)> {
    let group = page.group(show);
    let avg = if group.active_days > 0 { group.tokens / group.active_days } else { 0 };
    let mut f = vec![("stat/cost".to_string(), group.cost_usd.unwrap_or(0.0)), ("stat/avg".to_string(), avg as f64)];
    f.extend(page.rows.iter().map(|r| (format!("share/{}", r.model), value(r, m))));
    f
}

pub fn show(v: f64, m: Measure) -> String {
    match m {
        Measure::Tokens => format::tokens(v as i64),
        Measure::Cost => format::cost(Some(v)),
        Measure::Calls => format::grouped(v as i64),
    }
}

/// The rows shown, in order under the measure: biggest first, ties by tokens,
/// then by name so the order never flickers.
pub fn sorted(page: &ModelsPage, m: Measure, show: Option<Weights>) -> Vec<&ModelRow> {
    let mut rows: Vec<&ModelRow> = page.rows_in(show).collect();
    rows.sort_by(|a, b| {
        value(b, m).total_cmp(&value(a, m)).then(b.tokens.cmp(&a.tokens)).then_with(|| a.model.cmp(&b.model))
    });
    rows
}

/// The colours behind a model page: the open card's model, or the list's
/// leaders under its measure.
pub fn palette(s: &State) -> Option<Palette> {
    if s.page != crate::state::Page::Models {
        return None;
    }
    let page = s.models.page.as_deref();
    let tints = Tints::new(page.into_iter().flat_map(|p| p.rows.iter().map(|r| r.model.as_str())));
    match s.models.card.as_ref() {
        Some(card) => Palette::families([tints.of(&card.model)]),
        None => Palette::families(sorted(page?, s.models.measure, s.models.show).iter().map(|r| tints.of(&r.model))),
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let Some(page) = s.models.page.as_deref() else {
        return waiting(s);
    };
    let roomy = cx.window_size().0 >= ROOMY;
    let m = s.models.measure;
    // Over every model, so none changes colour when the page narrows.
    let tints = Tints::new(page.rows.iter().map(|r| r.model.as_str()));
    let rows = sorted(page, m, s.models.show);
    let total: f64 = rows.iter().map(|r| value(r, m)).sum();
    col()
        .key("models")
        .w_full()
        .child(rise(head(s, page, &rows), 0))
        .child(rise(stats(s, page, &rows, total, &tints, roomy), 1))
        .child(rise(
            row()
                .key("models/mid")
                .w_full()
                .px(GUTTER)
                .pt(36.0)
                .gap(if roomy { 56.0 } else { 40.0 })
                .items_start()
                // Near TT1's proportions: the top six get the room, the
                // leaderboard a narrower column whose sentences still fit.
                .child(
                    col()
                        .key("models/share")
                        .grow(if roomy { 1.2 } else { 1.3 })
                        .min_w(0.0)
                        .child(
                            text(format!(
                                "{} share — top 6",
                                match m {
                                    Measure::Tokens => "token",
                                    Measure::Cost => "cost",
                                    Measure::Calls => "call",
                                }
                            ))
                            .font(theme::CAPTION)
                            .color(theme::dim())
                            .mb(16.0),
                        )
                        .child(share_bars::view(
                            &rows
                                .iter()
                                .take(6)
                                .map(|r| Bar {
                                    model: &r.model,
                                    logo: r.logo,
                                    value: value(r, m),
                                    label: show(s.counted(&format!("share/{}", r.model), value(r, m)), m),
                                    exact: show_exact(value(r, m), m),
                                })
                                .collect::<Vec<_>>(),
                            total,
                            &tints,
                            s.models.share_hover.as_deref(),
                            roomy,
                        )),
                )
                .child(
                    col()
                        .key("models/feed")
                        .grow(if roomy { 0.8 } else { 0.7 })
                        .min_w(0.0)
                        .child(
                            row()
                                .items_center()
                                .gap(10.0)
                                .mb(8.0)
                                // A steady glow, not the mockup's pulse: nothing animates at rest.
                                .child(theme::glow(crate::shell::dot(6.0, theme::live()), theme::live(), 10.0))
                                .child(text("leaderboard").font(theme::CAPTION).color(theme::text()))
                                .child(text(format!("· {}", range_text(s.models.range))).font(theme::CAPTION).color(theme::dim())),
                        )
                        .child(feed::view(&page.group(s.models.show).feed, &tints, &s.models.open, roomy)),
                ),
            2,
        ))
        .child(rise(table(s, &rows, &tints), 3))
}

fn head(s: &State, page: &ModelsPage, rows: &[&ModelRow]) -> El {
    let m = s.models.measure;
    let group = page.group(s.models.show);
    let shows = row().gap(10.0).children(SHOWS.map(|x| {
        nav_word(format!("models/show/{}", show_label(x)), show_label(x), s.models.show == x, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            s.set_models_show(x);
        })
    }));
    let measures = row().gap(10.0).children(Measure::ALL.map(|x| {
        nav_word(format!("models/measure/{}", x.label()), x.label(), m == x, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            s.set_measure(x);
        })
    }));
    let ranges = row().gap(10.0).children(MODEL_RANGES.map(|r| {
        nav_word(format!("models/range/{}", r.label()), r.label(), s.models.range == r, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            s.set_models_range(r);
        })
    }));

    row()
        .key("models/head")
        .w_full()
        .px(GUTTER)
        .pt(40.0)
        .items_end()
        .justify_between()
        .gap(36.0)
        .child(
            col()
                .child(
                    text("models")
                        .font(theme::TITLE)
                        .color(theme::bright())
                        .text_shadow(0.0, 0.0, 40.0, Color::WHITE.alpha(0.14)),
                )
                .child(
                    text(format!(
                        "{} {} · {} calls · {}",
                        rows.len(),
                        models_label(s.models.show),
                        format::grouped(group.calls),
                        range_text(s.models.range)
                    ))
                    .font(theme::CAPTION)
                    .color(theme::soft())
                    .mt(10.0),
                ),
        )
        // The range keeps the corner, where every page has it.
        .child(row().gap(36.0).pb(2.0).child(shows).child(measures).child(ranges))
}

/// Who leads, who cost most, and the range's two totals, spread across the
/// page.
fn stats(s: &State, page: &ModelsPage, rows: &[&ModelRow], total: f64, tints: &Tints<'_>, roomy: bool) -> El {
    let m = s.models.measure;
    let group = page.group(s.models.show);
    let (name_font, figure_font, mark) =
        if roomy { (theme::LEAD_NAME, theme::STAT, 26.0) } else { (theme::NAME_STAT, theme::CARD_STAT, 18.0) };
    let label = |t: String| text(t).font(theme::CAPTION).color(theme::dim()).mt(8.0).truncate();
    // The two names give way before the figures do.
    let mut stats = row()
        .key("models/stats")
        .w_full()
        .px(GUTTER)
        .pt(30.0)
        .items_end()
        .justify_between()
        .gap(if roomy { 40.0 } else { 24.0 });
    if let Some(lead) = rows.first() {
        let (family, rank) = tints.of(&lead.model);
        let color = theme::family_color(family, rank);
        stats = stats.child(
            col()
                .key("stat/lead")
                .shrink()
                .min_w(0.0)
                .child(
                    row()
                        .items_center()
                        .gap(10.0)
                        .child(glyphs::crown(color, mark * 0.85))
                        .child(logos::mark(lead.logo, color, mark))
                        .child(
                            text(lead.model.clone())
                                .font(name_font)
                                .color(theme::family_text(family, rank))
                                .text_shadow(0.0, 0.0, 22.0, color)
                                .truncate(),
                        ),
                )
                .child(label(format!(
                    "top model · {:.1}% of {}",
                    if total > 0.0 { value(lead, m) / total * 100.0 } else { 0.0 },
                    m.label()
                ))),
        );
    }
    if let Some(dear) = rows.iter().filter(|r| r.cost_usd.is_some()).max_by(|a, b| {
        a.cost_usd.unwrap_or(0.0).total_cmp(&b.cost_usd.unwrap_or(0.0))
    }) {
        stats = stats.child(
            col()
                .key("stat/dear")
                .shrink()
                .min_w(0.0)
                .child(
                    row()
                        .items_center()
                        .gap(10.0)
                        .child(logos::mark(dear.logo, tints.color(&dear.model), mark))
                        .child(text(dear.model.clone()).font(name_font).color(tints.text(&dear.model)).truncate()),
                )
                .child(label(format!("costliest · {} est.", format::cost(dear.cost_usd)))),
        );
    }
    let figure = |key: &str, v: f64, show: fn(f64) -> String| {
        let shown = show(s.counted(&format!("stat/{key}"), v));
        crate::shell::figure(format!("stat/{key}/value"), shown, show(v), figure_font, theme::bright())
    };
    let avg = if group.active_days > 0 { group.tokens / group.active_days } else { 0 };
    stats
        .child(
            col()
                .key("stat/cost")
                .child(if group.cost_usd.is_some() {
                    figure("cost", group.cost_usd.unwrap_or(0.0), |v| format::cost(Some(v)))
                } else {
                    figure("cost", 0.0, |_| format::cost(None))
                })
                .child(label(format!("est. cost · {} tokens", format::tokens(group.tokens)))),
        )
        .child(
            col()
                .key("stat/avg")
                .child(figure("avg", avg as f64, |v| format::tokens(v.round() as i64)))
                .child(label(format!("tokens / day · {} active days", group.active_days))),
        )
}

/// The table's columns: rank, model, harnesses, tokens, 90d trend, calls,
/// avg/day, est. cost. Each has the width its content needs and a share of
/// what is left, so a wide window spaces every column a little further apart
/// instead of opening one blank stretch.
fn columns() -> [GridTrack; 8] {
    [
        GridTrack::fixed(50.0),
        GridTrack::new(214.0, 1.0),
        GridTrack::new(268.0, 0.8),
        GridTrack::new(92.0, 0.45),
        GridTrack::new(220.0, 0.35),
        GridTrack::new(76.0, 0.4),
        GridTrack::new(80.0, 0.4),
        GridTrack::new(96.0, 0.45),
    ]
}

fn cell() -> El {
    row().px(10.0).py(10.5).items_center().min_w(0.0)
}

fn figure(shown: String, lead: bool) -> El {
    let t = text(shown).align(Align::End).w_full();
    if lead { t.font(theme::MONO_LEAD).color(theme::bright()) } else { t.font(theme::MONO_SM).color(theme::dim()) }
}

/// Est. cost is the column people look for besides the sort measure, so it
/// rests a step above the other non-leading figures rather than dimming with
/// them.
fn cost_figure(shown: String, lead: bool) -> El {
    if lead {
        figure(shown, true)
    } else {
        text(shown).align(Align::End).w_full().font(theme::MONO_CELL).color(theme::soft())
    }
}

fn table(s: &State, rows: &[&ModelRow], tints: &Tints<'_>) -> El {
    let m = s.models.measure;
    let query = s.models.search.text.trim().to_lowercase();
    let shown: Vec<(usize, &ModelRow)> =
        rows.iter().copied().enumerate().filter(|(_, r)| query.is_empty() || r.model.to_lowercase().contains(&query)).collect();

    let heading = |label: &str, on: Option<Measure>, align: Align| {
        let active = on == Some(m);
        let rest = if on == Some(Measure::Cost) { theme::soft() } else { theme::axis() };
        let mut t = cell().child(
            text(label.to_string())
                .font(theme::LABEL)
                .color(if active { theme::text() } else { rest })
                .align(align)
                .w_full(),
        );
        if let Some(x) = on {
            t = t.cursor(Cursor::Pointer).role("button").on_press(move |s: &mut State| s.set_measure(x));
        }
        t.pt(0.0).pb(10.0)
    };
    let header = row()
        .key("models/table/head")
        .w_full()
        .grid_columns(&columns())
        // Pinned, it hides the rows passing under it and fades out at its
        // foot: no hard edge.
        .linear_gradient(std::f32::consts::PI, [(0.0, theme::bg()), (0.66, theme::bg()), (1.0, Color::TRANSPARENT)])
        .pb(8.0)
        .sticky_top(0.0)
        .child(heading("#", None, Align::Start))
        .child(heading("model", None, Align::Start))
        .child(heading("harnesses", None, Align::Start))
        .child(heading("tokens", Some(Measure::Tokens), Align::End))
        .child(heading("90d trend", None, Align::Start).pl(24.0))
        .child(heading("calls", Some(Measure::Calls), Align::End))
        .child(heading("avg / day", None, Align::End))
        .child(heading("est. cost", Some(Measure::Cost), Align::End));

    let mut version = DefaultHasher::new();
    (m, s.models.show, s.models.range, &query, shown.len()).hash(&mut version);
    for (rank, r) in &shown {
        let (family, frank) = tints.of(&r.model);
        (rank, &r.model, family, frank, r.logo.map(|b| b as usize), r.tokens, r.calls, r.active_days, r.cost_usd.map(f64::to_bits))
            .hash(&mut version);
        r.harnesses.hash(&mut version);
        r.trend.hash(&mut version);
    }
    let body = rune::memo("models/table/rows", version.finish(), || {
        let mut body = col().key("models/table/rows").w_full();
        for (rank, r) in &shown {
            body = body.child(model_row(*rank, r, m, tints));
        }
        if shown.is_empty() {
            let none = models_label(s.models.show);
            let why = match s.models.range {
                _ if !query.is_empty() => format!("no {} match “{}”", none, s.models.search.text.trim()),
                Range::All => format!("no {none} yet"),
                range => format!("no {none} in the {}", range_text(range)),
            };
            body = body.child(text(why).font(theme::CAPTION).color(theme::dim()).px(10.0).py(14.0));
        }
        body
    });

    let count = if query.is_empty() { rows.len().to_string() } else { format!("{} of {}", shown.len(), rows.len()) };
    col()
        .key("models/table")
        .w_full()
        .px(GUTTER)
        .pt(32.0)
        .pb(52.0)
        .child(
            row()
                .key("models/table/bar")
                .w_full()
                .items_center()
                .justify_between()
                .mb(12.0)
                .child(
                    row()
                        .gap(8.0)
                        .child(text(format!("{} models", show_label(s.models.show))).font(theme::CAPTION).color(theme::dim()))
                        .child(text(count).font(theme::MONO_SM).color(theme::figure())),
                )
                .child(search_field(&s.models.search, "find a model", "models/search", |s: &mut State| &mut s.models.search)),
        )
        .child(header)
        .child(body)
}

fn model_row(rank: usize, r: &ModelRow, m: Measure, tints: &Tints<'_>) -> El {
    let (family, frank) = tints.of(&r.model);
    let color = theme::family_color(family, frank);
    // The two biggest, then how many more: every row stays one line tall.
    const SHOWN: usize = 2;
    let mut harnesses = row().gap(6.0).items_center().children(r.harnesses.iter().take(SHOWN).map(|(source, tokens)| {
        marks::capsule(source, (r.tokens > 0).then(|| *tokens as f64 / r.tokens as f64))
    }));
    if r.harnesses.len() > SHOWN {
        harnesses = harnesses.child(text(format!("+{}", r.harnesses.len() - SHOWN)).font(theme::MONO_XS).color(theme::dim()));
    }
    let avg = if r.active_days > 0 { r.tokens / r.active_days } else { 0 };
    let model = r.model.clone();
    row()
        // Keyed by name: a measure switch slides each row to its new place.
        .key(format!("models/row/{}", r.model))
        .w_full()
        .grid_columns(&columns())
        .radius(12.0)
        .hover_fill(Color::WHITE.alpha(0.04))
        .hover_group()
        .cursor(Cursor::Pointer)
        .role("button")
        .label(r.model.clone())
        .on_press(move |s: &mut State| s.open_card(model.clone()))
        .child(cell().child(marks::rank_tile(rank + 1, family, frank)))
        .child(cell().gap(9.0).child(logos::mark(r.logo, color, logos::SMALL)).child(
            text(r.model.clone()).font(theme::BODY).color(theme::text()).group_color(theme::family_text(family, frank)).truncate(),
        ))
        .child(cell().clip_fade_x_edges(0.0, 16.0).child(harnesses))
        .child(cell().child(figure(format::tokens(r.tokens), m == Measure::Tokens)))
        .child(cell().pl(24.0).child(sparkline::view(&r.model, &r.trend, color)))
        .child(cell().child(figure(format::grouped(r.calls), m == Measure::Calls)))
        .child(cell().child(figure(format::tokens(avg), false)))
        .child(cell().child(cost_figure(format::cost(r.cost_usd), m == Measure::Cost)))
}

/// The void's search field: a soft capsule that brightens when focused, with
/// a steady caret (a blinking one would keep frames running).
pub fn search_field(
    edit: &rune::TextEdit,
    placeholder: &str,
    key: &str,
    lens: impl for<'a> Fn(&'a mut State) -> &'a mut rune::TextEdit + 'static,
) -> El {
    let focused = edit.focused;
    row()
        .key(format!("{key}/box"))
        .w(180.0)
        .h(30.0)
        .px(12.0)
        .radius(15.0)
        .items_center()
        .fill(Color::WHITE.alpha(if focused { 0.08 } else { 0.05 }))
        .border(1.0, Color::WHITE.alpha(if focused { 0.14 } else { 0.0 }))
        .child(
            text_input(edit, theme::CAPTION)
                .key(key.to_string())
                .label(placeholder.to_string())
                .color(theme::text())
                .placeholder(placeholder.to_string(), theme::axis())
                .single_line()
                .caret_blink(false)
                .w_full()
                .on_edit(lens),
        )
}
