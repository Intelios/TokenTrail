//! Compare: one matchup board. The pair and equal-spend headline sit above
//! the token race; a side panel switches between the tape, shared places and
//! work rhythm. Everything numeric comes from `pages::compare` in core.
//!
//! A chooser takes the board's place until both models are picked and their
//! snapshot has landed. The pair bar, lens and daily/running switch are local:
//! only a new pair, range or spend asks the store for another snapshot.

use rune::{Align, Color, Cursor, Cx, El, col, el, row, text, text_input};
use tt_core::pages::compare::{
    ComparePage, Matchup, MileageKind, PlaceShare, Side, Spend, SpeedPair,
};

use crate::format;
use crate::pages::models::range_text;
use crate::pages::overview::waiting;
use crate::shell::{self, figure, nav_word, page_caption, page_head, page_title, rise};
use crate::state::{CompareLens, CompareSide, MODEL_RANGES, MilestoneScale, Page, RaceMode, State};
use crate::theme::{self, GUTTER, ProjectColors};
use crate::aurora::Palette;
use crate::widgets::{columns, compare_chart, marks, milestone_chart};

fn tokens(v: f64) -> String {
    format::tokens(v.round().max(0.0) as i64)
}

fn show_ratio(r: f64) -> String {
    if r >= 10.0 { format!("{r:.0}×") } else { format!("{r:.1}×") }
}

fn millis(ms: f64) -> String {
    if ms >= 1000.0 { format!("{:.1}s", ms / 1000.0) } else { format!("{ms:.0}ms") }
}

fn tps(v: f64) -> String {
    format!("{v:.1} tok/s")
}

fn pct(v: f64) -> String {
    format!("{:.1}%", v * 100.0)
}

fn tinted<'a>(_s: &State, page: &'a ComparePage) -> marks::Tints<'a> {
    marks::Tints::new(page.catalog.iter().map(|c| c.model.as_str()))
}

/// The counted headline figures, keyed by the model so swapping sides never
/// starts a count and a range or spend change counts them from where they were.
pub fn figures(page: &ComparePage, flipped: bool) -> Vec<(String, f64)> {
    let Some(m) = page.matchup.as_ref().map(|m| m.oriented(flipped)) else { return Vec::new() };
    let mut out = Vec::with_capacity(6);
    for (side, spend_tokens, wins) in [
        (&m.first, m.mileage.first_tokens, m.race.first_wins),
        (&m.second, m.mileage.second_tokens, m.race.second_wins),
    ] {
        out.push((format!("compare/tokens/{}", side.model), side.tokens as f64));
        out.push((format!("compare/spend/{}", side.model), spend_tokens.unwrap_or(0.0)));
        out.push((format!("compare/wins/{}", side.model), wins as f64));
    }
    out
}

/// The two colours behind the page, each model's on its own side.
pub fn palette(s: &State) -> Option<Palette> {
    if s.place() != crate::state::Place::Page(Page::Compare) {
        return None;
    }
    let page = s.compare.page.as_deref()?;
    let m = page.matchup.as_ref()?.oriented(s.compare.flipped());
    let tints = tinted(s, page);
    Some(Palette::sides(tints.color(&m.first.model), tints.color(&m.second.model)))
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let Some(page) = s.compare.page.as_deref() else {
        if let Some(e) = &s.compare.error {
            return col()
                .key("compare")
                .w_full()
                .px(GUTTER)
                .pt(40.0)
                .child(text(format!("couldn't read the matchup: {e}")).font(theme::BODY).color(theme::dim()));
        }
        return waiting(s);
    };
    let c = &s.compare;
    let tints = tinted(s, page);
    let sub = if c.first.is_some() && c.second.is_some() {
        format!("one matchup, measured usage only · {}", range_text(c.range))
    } else if page.catalog.len() < 2 {
        "two visible models make a matchup".into()
    } else {
        format!("{} visible models · pick two to build a matchup", page.catalog.len())
    };
    let roomy = shell::roomy(cx);
    // What the window leaves under the header.
    let room = cx.window_size().1 - shell::page_head_h(roomy);
    // The board starts at a height that fits 800 pt; extra window height goes
    // into the race and detail panel instead of collecting under the page.
    let chart_h = (room - 540.0).clamp(188.0, 560.0);
    let mut body = col().key("compare").w_full();
    body = body.child(rise(head(s, sub, roomy), 0));
    if let Some(e) = &c.error {
        body = body.child(row().w_full().px(GUTTER).pt(8.0).child(text(format!("couldn't read that matchup: {e}")).font(theme::LABEL).color(theme::dim())));
    }
    body = body.child(rise(seats(s, page, &tints), 1));
    let preview_h = (room - 549.0).clamp(180.0, 440.0);
    if c.choosing.is_some() || page.matchup.is_none() {
        body = body.child(rise(builder(s, page, &tints, preview_h), 2));
    } else if let Some(m) = s.compare.matchup() {
        body = body.child(board(s, page, &m, &tints, chart_h));
    }
    body
}

fn head(s: &State, sub: String, roomy: bool) -> El {
    let ranges = row().gap(10.0).children(MODEL_RANGES.map(|r| {
        nav_word(
            format!("compare/range/{}", r.label()),
            r.label(),
            s.compare.range == r,
            theme::NAV_SM,
            move |s: &mut State, _: &mut rune::Tx| s.set_compare_range(r),
        )
    }));
    page_head("compare", page_title("compare"), page_caption(sub), Some(ranges), roomy)
}

fn open_chooser(s: &mut State, side: CompareSide) {
    s.compare.choosing = Some(side);
    s.compare.search_first = rune::TextEdit::default();
    s.compare.search_second = rune::TextEdit::default();
    s.compare.preview = None;
}

fn seat(s: &State, page: &ComparePage, tints: &marks::Tints, side: CompareSide) -> El {
    let (model, align, label) = match side {
        CompareSide::First => (s.compare.first.as_deref(), Align::Start, "choose first model"),
        CompareSide::Second => (s.compare.second.as_deref(), Align::End, "choose second model"),
    };
    let color = model.map(|m| tints.color(m)).unwrap_or_else(theme::project_other);
    let text_color = model.map(|m| tints.text(m)).unwrap_or_else(theme::axis);
    let profile = model.and_then(|m| {
        page.matchup
            .as_ref()
            .and_then(|p| (p.first.model == m).then_some(&p.first).or_else(|| (p.second.model == m).then_some(&p.second)))
    });
    let name = model.unwrap_or(label);
    let meta = profile
        .map(|p| format!("{} measured · {} active days", tokens(p.tokens as f64), p.active_days))
        .unwrap_or_else(|| {
            if s.compare.choosing == Some(side) && model.is_none() {
                "choosing now".into()
            } else if model.is_none() {
                String::new()
            } else {
                "click to search every visible model".into()
            }
        });
    let name_font = if model.is_some() { theme::STAT_NAME } else { theme::SMALL_STAT };
    let dot = row().items_center().gap(9.0).child(
        el().size(8.0, 8.0).radius(4.0).fill(color).drop_shadow(0.0, 0.0, 12.0, color),
    );
    let dot = if let Some(f) = model { dot.child(text(f.to_uppercase()).font(theme::MONO_XXS).color(text_color)) } else { dot };
    let seat = col();
    // Packed to its own edge whole: `align` moves text only inside its box.
    let seat = if side == CompareSide::Second { seat.items_end() } else { seat };
    seat.key(format!("compare/seat/{side:?}"))
        .grow(1.0)
        .min_w(0.0)
        .gap(0.0)
        .hover_brightness(1.08)
        .cursor(Cursor::Pointer)
        .role("button")
        .on_press(move |s: &mut State, _: &mut rune::Tx| open_chooser(s, side))
        .child(dot.key(format!("compare/seat/{side:?}/label")))
        .child(
            text(name.to_string())
                .key(format!("compare/seat/{side:?}/name"))
                .font(name_font)
                .color(if model.is_some() { text_color } else { theme::dim() })
                .mt(6.0)
                .max_w(520.0)
                .align(align),
        )
        .child(text(meta).key(format!("compare/seat/{side:?}/meta")).font(theme::MONO_XS).color(theme::axis()).mt(7.0).align(align))
}

fn swap_button(enabled: bool) -> El {
    let color = if enabled { theme::figure() } else { theme::axis().alpha(0.35) };
    let b = row()
        .key("compare/swap")
        .size(40.0, 40.0)
        .radius(20.0)
        .center()
        .fill(if enabled { Color::WHITE.alpha(0.05) } else { Color::WHITE.alpha(0.02) })
        .hover_fill(Color::WHITE.alpha(0.09))
        .child(text("⇄").font(theme::NAV_SM).color(color));
    if enabled {
        b.cursor(Cursor::Pointer)
            .role("button")
            .on_press(|s: &mut State, _: &mut rune::Tx| {
                if s.compare.first.is_some() && s.compare.second.is_some() {
                    std::mem::swap(&mut s.compare.first, &mut s.compare.second);
                    s.compare.hover = None;
                    s.compare.milestone_hover = None;
                }
            })
    } else {
        b
    }
}

fn seats(s: &State, page: &ComparePage, tints: &marks::Tints) -> El {
    row()
        .key("compare/seats")
        .w_full()
        .px(GUTTER)
        .pt(22.0)
        .items_center()
        .gap(14.0)
        .child(seat(s, page, tints, CompareSide::First))
        .child(swap_button(s.compare.first.is_some() && s.compare.second.is_some() && s.compare.choosing.is_none()))
        .child(seat(s, page, tints, CompareSide::Second))
}

fn picker_search(edit: &rune::TextEdit, side: CompareSide) -> El {
    let key = side_key(side);
    row()
        .w_full()
        .h(34.0)
        .px(14.0)
        .radius(17.0)
        .items_center()
        .fill(Color::WHITE.alpha(if edit.focused { 0.08 } else { 0.05 }))
        .border(1.0, Color::WHITE.alpha(if edit.focused { 0.14 } else { 0.0 }))
        .child(
            text_input(edit, theme::CAPTION)
                .key(format!("compare/search/{key}"))
                .label("find a model")
                .color(theme::text())
                .placeholder("find a model", theme::axis())
                .single_line()
                .caret_blink(false)
                .w_full()
                .on_edit(move |s: &mut State| match side {
                    CompareSide::First => &mut s.compare.search_first,
                    CompareSide::Second => &mut s.compare.search_second,
                }),
        )
}

fn side_key(side: CompareSide) -> &'static str {
    match side {
        CompareSide::First => "first",
        CompareSide::Second => "second",
    }
}

fn pick(s: &mut State, side: CompareSide, model: String) {
    let c = &mut s.compare;
    let same_as_other = match side {
        CompareSide::First => c.second.as_deref() == Some(model.as_str()),
        CompareSide::Second => c.first.as_deref() == Some(model.as_str()),
    };
    match side {
        CompareSide::First if same_as_other => {
            if c.first.is_some() {
                let old = c.first.take();
                c.first = c.second.take();
                c.second = old;
            } else {
                c.second = None;
                c.first = Some(model);
            }
        }
        CompareSide::Second if same_as_other => {
            if c.second.is_some() {
                let old = c.second.take();
                c.second = c.first.take();
                c.first = old;
            } else {
                c.first = None;
                c.second = Some(model);
            }
        }
        CompareSide::First => c.first = Some(model),
        CompareSide::Second => c.second = Some(model),
    }
    c.search_first = rune::TextEdit::default();
    c.search_second = rune::TextEdit::default();
    c.preview = None;
    c.hover = None;
    let has_landed_pair = match (c.first.as_deref(), c.second.as_deref(), c.page.as_deref().and_then(|p| p.matchup.as_ref())) {
        (Some(a), Some(b), Some(m)) => {
            (m.first.model == a && m.second.model == b) || (m.first.model == b && m.second.model == a)
        }
        _ => false,
    };
    if c.first.is_some() && c.second.is_some() {
        if has_landed_pair {
            c.choosing = None;
        }
    } else {
        c.choosing = Some(if c.first.is_none() { CompareSide::First } else { CompareSide::Second });
    }
}

fn builder(s: &State, page: &ComparePage, tints: &marks::Tints, preview_h: f32) -> El {
    let c = &s.compare;
    if page.catalog.len() < 2 {
        return row()
            .w_full()
            .px(GUTTER)
            .pt(22.0)
            .child(text("use at least two visible models in your harnesses, then come back here").font(theme::BODY).color(theme::dim()));
    }
    let left = picker(s, page, tints, CompareSide::First);
    let right = picker(s, page, tints, CompareSide::Second);
    let preview_model = c
        .preview
        .as_deref()
        .filter(|m| page.catalog.iter().any(|c| c.model == *m))
        .map(str::to_string)
        .or_else(|| match c.choosing {
            Some(CompareSide::First) => c.first.clone(),
            Some(CompareSide::Second) => c.second.clone(),
            None => None,
        })
        .or_else(|| c.first.clone())
        .or_else(|| c.second.clone())
        .or_else(|| page.catalog.first().map(|m| m.model.clone()));
    let preview = preview_model
        .and_then(|m| preview_panel(page, tints, &m, preview_h))
        .unwrap_or_else(|| col().w_full().h(preview_h));
    col()
        .key("compare/builder")
        .w_full()
        .px(GUTTER)
        .pt(10.0)
        .child(row().w_full().gap(20.0).items_start().flex_wrap().child(left).child(right))
        .child(preview.mt(20.0))
}

fn picker(s: &State, page: &ComparePage, tints: &marks::Tints, side: CompareSide) -> El {
    let c = &s.compare;
    let key = side_key(side);
    let editing = match side {
        CompareSide::First => &c.search_first,
        CompareSide::Second => &c.search_second,
    };
    let current = match side {
        CompareSide::First => c.first.as_deref(),
        CompareSide::Second => c.second.as_deref(),
    };
    let q = editing.text.trim().to_lowercase();
    let list: Vec<&tt_core::pages::compare::ModelChoice> = page
        .catalog
        .iter()
        .filter(|m| q.is_empty() || m.model.to_lowercase().contains(&q))
        .collect();
    let mut panel = col()
        .key(format!("compare/picker/{key}"))
        .grow(1.0)
        .min_w(320.0)
        .px(14.0)
        .py(12.0)
        .radius(18.0)
        .fill(Color::srgba(0x0e0e0ee0))
        .backdrop_blur(14.0)
        .border(1.0, Color::WHITE.alpha(0.055))
        .drop_shadow(0.0, 0.0, 36.0, Color::BLACK.alpha(0.65))
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(12.0)
                .child(
                    text(format!("{} model", if side == CompareSide::First { "first" } else { "second" }))
                        .font(theme::MONO_XXS)
                        .color(theme::axis()),
                )
                .child(match current {
                    Some(m) => text(m.to_string()).font(theme::MONO_XXS).color(tints.text(m)).max_w(250.0).align(Align::End),
                    None => text("").font(theme::MONO_XXS).color(theme::axis()),
                }),
        )
        .child(picker_search(editing, side).mt(8.0));
    if let Some(e) = &c.error {
        panel = panel.child(text(format!("couldn't read that matchup: {e}")).font(theme::LABEL).color(theme::dim()).mt(8.0));
    }

    let mut rows = col()
        .key(format!("compare/picker/{key}/list"))
        .w_full()
        .h(252.0)
        .mt(8.0)
        .clip_y()
        .scroll(rune::ScrollSpec { stick_bottom: false });
    let mut count = 0usize;
    for m in list {
        let color = tints.color(&m.model);
        let family = tt_core::families::family_for(&m.model);
        let selected = current == Some(m.model.as_str());
        let name = m.model.clone();
        let hover_name = m.model.clone();
        let line = row()
            .key(format!("compare/pick/{key}/{}", m.model))
            .w_full()
            .h(34.0)
            .px(8.0)
            .radius(9.0)
            .items_center()
            .gap(12.0)
            .hover_fill(Color::WHITE.alpha(0.045))
            .cursor(Cursor::Pointer)
            .on_hover_change(move |s: &mut State, inside, _: &mut rune::Tx| {
                if inside {
                    if s.compare.preview.as_deref() != Some(hover_name.as_str()) {
                        s.compare.preview = Some(hover_name.clone());
                    }
                } else if s.compare.preview.as_deref() == Some(hover_name.as_str()) {
                    s.compare.preview = None;
                }
            })
            .on_press(move |s: &mut State, _: &mut rune::Tx| pick(s, side, name.clone()))
            .child(col().w(20.0).center().child(el().size(8.0, 8.0).radius(4.0).fill(color).drop_shadow(0.0, 0.0, 9.0, color)))
            .child(text(m.model.clone()).font(theme::CAPTION).color(if selected { theme::bright() } else { theme::text() }).grow(1.0).min_w(0.0))
            .child(text(family).font(theme::MONO_XXS).color(theme::axis()).w(92.0).align(Align::End))
            .child(text(tokens(m.tokens as f64)).font(theme::MONO_XS).color(theme::dim()).w(60.0).align(Align::End));
        rows = rows.child(if selected { line.fill(Color::WHITE.alpha(0.06)) } else { line });
        count += 1;
    }
    if count == 0 {
        panel = panel.child(text("no visible model matches that search").font(theme::CAPTION).color(theme::dim()).mt(18.0));
    } else {
        panel = panel.child(rows);
    }
    panel
}

fn preview_panel(page: &ComparePage, tints: &marks::Tints, model: &str, height: f32) -> Option<El> {
    let (rank, choice) = page.catalog.iter().enumerate().find(|(_, m)| m.model == model)?;
    let color = tints.color(model);
    let text_color = tints.text(model);
    let family = tt_core::families::family_for(model);
    let total: i64 = page.catalog.iter().map(|m| m.tokens).sum();
    let share = if total > 0 { choice.tokens as f32 / total as f32 } else { 0.0 };
    let stat = |label: &str, value: String| {
        col()
            .grow(1.0)
            .min_w(0.0)
            .child(text(label.to_string()).font(theme::MONO_XXS).color(theme::axis()))
            .child(text(value).font(theme::SMALL_STAT).color(theme::bright()).mt(5.0))
    };
    Some(
        col()
            .key("compare/preview")
            .w_full()
            .h(height)
            .px(26.0)
            .py(18.0)
            .radius(20.0)
            .fill(color.alpha(0.065))
            .drop_shadow(0.0, -10.0, 44.0, color.alpha(0.12))
            .justify_between()
            .child(
                row()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(16.0)
                    .child(
                        row()
                            .items_center()
                            .gap(10.0)
                            .child(el().size(8.0, 8.0).radius(4.0).fill(color).drop_shadow(0.0, 0.0, 10.0, color))
                            .child(text(family.to_uppercase()).font(theme::MONO_XXS).color(text_color))
                            .child(text(format!("#{} by measured usage", rank + 1)).font(theme::MONO_XXS).color(theme::axis())),
                    )
                    .child(text("all-time measured profile".to_string()).font(theme::MONO_XXS).color(theme::axis())),
            )
            .child(
                row()
                    .w_full()
                    .items_end()
                    .justify_between()
                    .gap(24.0)
                    .child(text(choice.model.clone()).font(theme::STAT_NAME).color(text_color).max_w(700.0))
                    .child(
                        row()
                            .items_baseline()
                            .gap(7.0)
                            .child(text(tokens(choice.tokens as f64)).font(theme::STAT).color(theme::bright()))
                            .child(text("measured tokens").font(theme::MONO_XXS).color(theme::axis())),
                    ),
            )
            .child(
                col()
                    .w_full()
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .items_baseline()
                            .child(text("share of measured usage".to_string()).font(theme::MONO_XXS).color(theme::axis()))
                            .child(text(pct(share as f64)).font(theme::MONO_XXS).color(text_color)),
                    )
                    .child(
                        row()
                            .w_full()
                            .h(7.0)
                            .mt(7.0)
                            .radius(4.0)
                            .fill(Color::WHITE.alpha(0.04))
                            .clip_x()
                            .child(el().w_frac(share.clamp(0.012, 1.0)).h_full().radius(4.0).fill(color).drop_shadow(0.0, 0.0, 12.0, color.alpha(0.35))),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(22.0)
                    .child(stat("calls", format::grouped(choice.calls)))
                    .child(stat("active days", format::grouped(choice.active_days)))
                    .child(stat(
                        if choice.harnesses == 1 { "harness" } else { "harnesses" },
                        format::grouped(choice.harnesses),
                    ))
                    .child(stat("est. cost", format::cost(choice.cost_usd))),
            ),
    )
}

fn board(s: &State, page: &ComparePage, m: &Matchup, tints: &marks::Tints, chart_h: f32) -> El {
    let colors = [tints.color(&m.first.model), tints.color(&m.second.model)];
    let texts = [tints.text(&m.first.model), tints.text(&m.second.model)];
    let mut body = col().key("compare/board").w_full().pb(56.0);
    body = body.child(rise(mileage(s, m, colors, texts), 1));
    let race = col().grow(1.0).min_w(420.0).child(race_panel(s, m, colors, texts, chart_h));
    body = body.child(rise(
        row().w_full().px(GUTTER).pt(12.0).gap(44.0).items_start().flex_wrap().child(race).child(detail_panel(s, page, m, colors, texts, chart_h)),
        2,
    ));
    body = body.child(rise(milestones(s, m, colors, texts), 3));
    body
}

fn hit_days(g: &tt_core::pages::compare::ModelGrowth, tier: &str) -> Option<i64> {
    g.hits.iter().find(|h| h.tier == tier).map(|h| h.days)
}

fn counted_days(s: &State, key: &str, days: Option<i64>) -> String {
    match days {
        None => "not yet".into(),
        Some(0) => "day 0".into(),
        Some(d) => format!("{}d", s.counted(key, d as f64).round().max(0.0) as i64),
    }
}

/// The milestone race: how many wall-clock days each model needed for 1m,
/// 10m, 100m, 500m and 1b measured tokens, counted from its own first use.
/// All time by nature — a windowed milestone means nothing, so the range
/// picker leaves this section alone.
fn milestones(s: &State, m: &Matchup, colors: [Color; 2], texts: [Color; 2]) -> El {
    let ms = &m.milestones;
    let scales = row().gap(16.0).children(
        [(MilestoneScale::Log, "log"), (MilestoneScale::Linear, "linear")].map(|(scale, label)| {
            nav_word(
                format!("compare/milestones/scale/{label}"),
                label,
                s.compare.milestone_scale == scale,
                theme::NAV_SM,
                move |s: &mut State, _: &mut rune::Tx| {
                    s.compare.milestone_scale = scale;
                    s.compare.milestone_hover = None;
                },
            )
        }),
    );
    let head = row()
        .w_full()
        .items_end()
        .justify_between()
        .gap(16.0)
        .child(
            row()
                .items_baseline()
                .gap(12.0)
                .child(text("milestones").font(theme::CAPTION).color(theme::dim()))
                .child(
                    text("wall-clock days from first measured use · all time")
                        .font(theme::LABEL)
                        .color(theme::axis()),
                ),
        )
        .child(scales);
    let swatch = |c: Color| if c.luminance() < 0.16 { c.mix(Color::WHITE, 0.28) } else { c };
    let sw0 = swatch(colors[0]);
    let sw1 = swatch(colors[1]);
    let mut legend = row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(16.0)
        .mt(10.0)
        .child(
            row()
                .gap(18.0)
                .child(
                    row()
                        .items_center()
                        .gap(7.0)
                        .child(
                            theme::halo(
                                el().size(14.0, 3.0).radius(1.5).fill(sw0),
                                sw0.alpha(0.5),
                                8.0,
                            ),
                        )
                        .child(text(m.first.model.clone()).font(theme::MONO_XS).color(theme::dim())),
                )
                .child(
                    row()
                        .items_center()
                        .gap(7.0)
                        .child(
                            row()
                                .gap(2.5)
                                .child(el().size(6.0, 2.5).radius(1.25).fill(sw1.alpha(0.9)))
                                .child(el().size(6.0, 2.5).radius(1.25).fill(sw1.alpha(0.9))),
                        )
                        .child(text(m.second.model.clone()).font(theme::MONO_XS).color(theme::dim())),
                ),
        );
    if let Some(note) = milestone_chart::day0_note(ms) {
        legend = legend.child(text(note).font(theme::MONO_XXS).color(theme::axis()));
    }
    let chart = milestone_chart::view(
        ms,
        [m.first.model.as_str(), m.second.model.as_str()],
        colors,
        texts,
        s.compare.milestone_scale,
        s.compare.milestone_hover,
        330.0,
    );

    // One cell per tier: both sides' days, the faster one in its colour.
    let mut strip = row().w_full().gap(16.0).mt(16.0).pt(14.0);
    strip = strip.child(columns::soft_line(0.08).absolute(0.0, 0.0).h(1.0));
    for &(target, tier) in &tt_core::pages::compare::MILESTONE_TIERS {
        let _ = target;
        let da = hit_days(&ms.first, tier);
        let db = hit_days(&ms.second, tier);
        let winner = match (da, db) {
            (Some(a), Some(b)) if a < b => Some(0),
            (Some(a), Some(b)) if b < a => Some(1),
            (Some(_), None) => Some(0),
            (None, Some(_)) => Some(1),
            _ => None,
        };
        let value = if da.is_none() && db.is_none() {
            text("not yet").font(theme::SMALL_STAT).color(theme::mute()).mt(6.0)
        } else {
            row()
                .items_baseline()
                .gap(6.0)
                .mt(6.0)
                .child(
                    text(counted_days(s, &format!("compare/milestones/{tier}/{}", m.first.model), da))
                        .font(theme::SMALL_STAT)
                        .color(if winner == Some(0) { texts[0] } else { theme::mute() }),
                )
                .child(text("/").font(theme::LABEL).color(theme::axis()))
                .child(
                    text(counted_days(s, &format!("compare/milestones/{tier}/{}", m.second.model), db))
                        .font(theme::SMALL_STAT)
                        .color(if winner == Some(1) { texts[1] } else { theme::mute() }),
                )
        };
        let cell = col()
            .key(format!("compare/milestones/cell/{tier}"))
            .grow(1.0)
            .min_w(0.0)
            .child(text(tier.to_string()).font(theme::MONO_XXS).color(theme::axis()))
            .child(value);
        strip = strip.child(cell);
    }

    let story = milestone_story(m);
    col()
        .key("compare/milestones")
        .w_full()
        .px(GUTTER)
        .pt(30.0)
        .child(head)
        .child(legend)
        .child(chart)
        .child(strip)
        .child(text(story).font(theme::LABEL).color(theme::dim()).mt(14.0))
}

/// The one-sentence readout under the strip: who ran ahead, by how much at
/// the widest tier, and how far the trailing model is from what it lacks.
fn milestone_story(m: &Matchup) -> String {
    let ms = &m.milestones;
    let mut wins = [0i64; 2];
    let mut widest: Option<(i64, &str, u8)> = None;
    for &(_, tier) in &tt_core::pages::compare::MILESTONE_TIERS {
        match (hit_days(&ms.first, tier), hit_days(&ms.second, tier)) {
            (Some(a), Some(b)) if a < b => {
                wins[0] += 1;
                if widest.is_none_or(|(g, _, _)| b - a > g) {
                    widest = Some((b - a, tier, 0));
                }
            }
            (Some(a), Some(b)) if b < a => {
                wins[1] += 1;
                if widest.is_none_or(|(g, _, _)| a - b > g) {
                    widest = Some((a - b, tier, 1));
                }
            }
            (Some(_), None) => wins[0] += 1,
            (None, Some(_)) => wins[1] += 1,
            _ => {}
        }
    }
    let mut parts = Vec::new();
    match (wins[0], wins[1]) {
        (0, 0) => {}
        (a, b) if a >= b => {
            let name = &m.first.model;
            let what = if b == 0 {
                "hit every milestone first".to_string()
            } else {
                format!("hit {a} of the milestones first")
            };
            let mut sentence = format!("{name} {what}");
            if let Some((gap, tier, 0)) = widest {
                sentence.push_str(&format!(" — {gap} days sooner to {tier}"));
            }
            parts.push(sentence);
        }
        (a, b) => {
            let name = &m.second.model;
            let what = if a == 0 {
                "hit every milestone first".to_string()
            } else {
                format!("hit {b} of the milestones first")
            };
            let mut sentence = format!("{name} {what}");
            if let Some((gap, tier, 1)) = widest {
                sentence.push_str(&format!(" — {gap} days sooner to {tier}"));
            }
            parts.push(sentence);
        }
    }
    for (g, name) in [(&ms.first, &m.first.model), (&ms.second, &m.second.model)] {
        if let Some((_, target, current)) = g.next_tier {
            parts.push(format!("{name} is at {} of {}", format::tokens(current), format::tokens(target)));
        }
    }
    if parts.is_empty() {
        return "neither model has reached a milestone yet".into();
    }
    parts.join(". ") + "."
}

fn spend_nav(s: &State) -> El {
    row().gap(16.0).children(Spend::ALL.map(|spend| {
        nav_word(
            format!("compare/spend/{}", spend.label()),
            spend.label(),
            s.compare.spend == spend,
            theme::NAV_SM,
            move |s: &mut State, _: &mut rune::Tx| {
                if s.compare.spend != spend {
                    s.compare.spend = spend;
                    s.compare.hover = None;
                    s.compare.milestone_hover = None;
                }
            },
        )
    }))
}

fn mileage(s: &State, m: &Matchup, colors: [Color; 2], texts: [Color; 2]) -> El {
    let head = row()
        .w_full()
        .items_end()
        .justify_between()
        .gap(24.0)
        .child(
            row()
                .items_baseline()
                .gap(12.0)
                .child(text("equal-cost mileage").font(theme::CAPTION).color(theme::dim()))
                .child(text("at each model's average est. rate in this range").font(theme::LABEL).color(theme::axis())),
        )
        .child(spend_nav(s));
    let mut section = col().key("compare/mileage").w_full().px(GUTTER).pt(10.0).child(head);
    match m.mileage.kind {
        MileageKind::Paid => {
            let a = m.mileage.first_tokens.unwrap_or(0.0);
            let b = m.mileage.second_tokens.unwrap_or(0.0);
            let max = a.max(b).max(1.0);
            let mut lanes = col().w_full().mt(8.0).gap(8.0);
            for (side_data, value, color, tc, outlined) in [
                (&m.first, a, colors[0], texts[0], false),
                (&m.second, b, colors[1], texts[1], true),
            ] {
                let frac = (value / max) as f32;
                let key = format!("compare/spend/{}", side_data.model);
                let shown = tokens(s.counted(&key, value));
                let settled = tokens(value);
                let num = figure(format!("{key}/num"), shown, settled, theme::CARD_STAT, theme::bright());
                let rate = side_data
                    .rate_per_mtok
                    .map(|r| {
                        let coverage = side_data
                            .priced_share
                            .filter(|s| *s > 0.0 && *s < 0.9995)
                            .map(|s| format!(" · {} priced", pct(s)))
                            .unwrap_or_default();
                        format!("{} / M tokens · est.{coverage}", format::cost(Some(r)))
                    })
                    .unwrap_or_default();
                let track = row()
                    .grow(1.0)
                    .min_w(0.0)
                    .h(30.0)
                    .radius(10.0)
                    .fill(Color::WHITE.alpha(0.035))
                    .clip_x()
                    .child(
                        el().key(format!("compare/mileage/fill/{}", side_data.model))
                            .w_frac(frac.clamp(0.012, 1.0))
                            .h_full()
                            .radius(10.0)
                            .fill(if outlined { color.alpha(0.16) } else { color })
                            .border(if outlined { 1.0 } else { 0.0 }, color)
                            .drop_shadow(0.0, 0.0, 28.0, color.alpha(if outlined { 0.25 } else { 0.45 })),
                    );
                lanes = lanes.child(
                    row()
                        .key(format!("compare/mileage/lane/{}", side_data.model))
                        .w_full()
                        .gap(24.0)
                        .items_center()
                        .child(
                            col()
                                .w(250.0)
                                .child(text(side_data.model.clone()).font(theme::CAPTION).color(tc).max_w(250.0))
                                .child(text(rate).font(theme::MONO_XXS).color(theme::axis()).mt(6.0)),
                        )
                        .child(track)
                        .child(row().w(176.0).justify_end().items_baseline().gap(5.0).child(num).child(text("tokens").font(theme::MONO_XXS).color(theme::axis()))),
                );
            }
            section = section.child(rise(lanes, 0));
            if let (Some(ratio), Some(leader)) = (m.mileage.ratio, m.mileage.leader) {
                let lead = if leader == 0 { &m.first } else { &m.second };
                section = section.child(
                    text(format!(
                        "{} returns {} {} for the same {} est. spend",
                        lead.model,
                        show_ratio(ratio),
                        "the tokens",
                        m.mileage.spend.label()
                    ))
                    .font(theme::LABEL)
                    .color(theme::dim())
                    .mt(13.0),
                );
            }
        }
        kind => {
            let why = match kind {
                MileageKind::BothFree => "both models are free at list prices".to_string(),
                MileageKind::FirstFree => format!("{} is free at list prices", m.first.model),
                MileageKind::SecondFree => format!("{} is free at list prices", m.second.model),
                _ => "cost mileage needs priced measured usage on both sides".into(),
            };
            let fallback = row().w_full().gap(44.0).mt(18.0).child(side_fallback(s, &m.first, texts[0])).child(side_fallback(s, &m.second, texts[1]));
            section = section.child(fallback).child(text(why).font(theme::LABEL).color(theme::dim()).mt(14.0));
        }
    }
    section
}

fn side_fallback(s: &State, side: &Side, color: Color) -> El {
    let key = format!("compare/tokens/{}", side.model);
    let shown = tokens(s.counted(&key, side.tokens as f64));
    let settled = tokens(side.tokens as f64);
    col()
        .grow(1.0)
        .child(figure(format!("{key}/fallback"), shown, settled, theme::CARD_STAT, color))
        .child(text(format!("{} · measured tokens", side.model)).font(theme::MONO_XS).color(theme::dim()).mt(8.0))
}

fn race_panel(s: &State, m: &Matchup, colors: [Color; 2], _texts: [Color; 2], chart_h: f32) -> El {
    let modes = row().gap(16.0).children([(RaceMode::Daily, "daily"), (RaceMode::Running, "running")].map(|(mode, label)| {
        nav_word(
            format!("compare/mode/{label}"),
            label,
            s.compare.mode == mode,
            theme::NAV_SM,
            move |s: &mut State, _: &mut rune::Tx| {
                s.compare.mode = mode;
                s.compare.hover = None;
                s.compare.milestone_hover = None;
            },
        )
    }));
    let head = row().w_full().items_end().justify_between().gap(16.0).child(
        row()
            .items_baseline()
            .gap(12.0)
            .child(text("token race").font(theme::CAPTION).color(theme::dim()))
            .child(
                text(match s.compare.mode {
                    RaceMode::Daily => "paired measured days, utc",
                    RaceMode::Running => "running measured totals",
                })
                .font(theme::LABEL)
                .color(theme::axis()),
            ),
    ).child(modes);

    let w1 = s.counted(&format!("compare/wins/{}", m.first.model), m.race.first_wins as f64).round() as i64;
    let w2 = s.counted(&format!("compare/wins/{}", m.second.model), m.race.second_wins as f64).round() as i64;
    let score = row()
        .w_full()
        .items_center()
        .gap(10.0)
        .mt(10.0)
        .child(
            row()
                .items_baseline()
                .gap(8.0)
                .child(figure(format!("compare/wins/{}/score", m.first.model), w1.to_string(), m.race.first_wins.to_string(), theme::STAT_NAME, theme::bright()))
                .child(text("—").font(theme::LABEL).color(theme::axis()))
                .child(figure(format!("compare/wins/{}/score", m.second.model), w2.to_string(), m.race.second_wins.to_string(), theme::STAT_NAME, theme::bright()))
                .child(text("days won").font(theme::MONO_XXS).color(theme::axis()).ml(4.0)),
        )
        .child(
            text(format!(
                "{} · {}{}",
                m.first.model,
                m.second.model,
                if m.race.ties > 0 { format!(" · {} {}", m.race.ties, if m.race.ties == 1 { "tie" } else { "ties" }) } else { String::new() }
            ))
            .font(theme::MONO_XS)
            .color(theme::dim())
            .grow(1.0)
            .min_w(0.0)
            .align(Align::End),
        );
    let legend = row()
        .gap(18.0)
        .mt(8.0)
        .child(
            row().items_center().gap(7.0)
                .child(el().size(14.0, 6.0).radius(3.0).fill(colors[0]).drop_shadow(0.0, 0.0, 8.0, colors[0].alpha(0.5)))
                .child(text(m.first.model.clone()).font(theme::MONO_XS).color(theme::dim())),
        )
        .child(
            row().items_center().gap(7.0)
                .child(el().size(14.0, 6.0).radius(3.0).fill(colors[1].alpha(0.16)).border(1.0, colors[1]))
                .child(text(m.second.model.clone()).font(theme::MONO_XS).color(theme::dim())),
        );
    let chart = compare_chart::view(
        &m.race,
        [m.first.model.as_str(), m.second.model.as_str()],
        colors,
        s.compare.mode,
        s.compare.hover,
        chart_h,
    );
    let stat = |label: &str, value: String, foot: String, accent: Color| {
        col()
            .grow(1.0)
            .min_w(0.0)
            .child(text(label.to_string()).font(theme::MONO_XXS).color(theme::axis()))
            .child(text(value).font(theme::SMALL_STAT).color(accent).mt(7.0))
            .child(text(foot).font(theme::MONO_XXS).color(theme::axis()).mt(5.0).max_w(220.0))
    };
    let lead_foot = match m.race.latest_leader {
        Some(0) => format!("{} leads last", m.first.model),
        Some(1) => format!("{} leads last", m.second.model),
        _ => "no overtake after the first leader".into(),
    };
    let gap = m
        .race
        .biggest_gap
        .as_ref()
        .map(|g| {
            let who = if g.side == 0 { &m.first.model } else { &m.second.model };
            (format::tokens(g.margin), format!("{who} · {}", format::short_date(&g.date)))
        })
        .unwrap_or_else(|| ("—".into(), "no day separated them".into()));
    let t1 = tokens(s.counted(&format!("compare/tokens/{}", m.first.model), m.first.tokens as f64));
    let t2 = tokens(s.counted(&format!("compare/tokens/{}", m.second.model), m.second.tokens as f64));
    let stats = row().w_full().gap(22.0).mt(10.0).child(stat(
        "cumulative lead changes",
        m.race.lead_changes.to_string(),
        lead_foot,
        theme::bright(),
    ))
    .child(stat("widest day", gap.0, gap.1, theme::bright()))
    .child(stat(
        "measured tokens",
        format!("{t1} / {t2}"),
        format!("{} / {} active days", m.first.active_days, m.second.active_days),
        theme::bright(),
    ));

    col()
        .key("compare/race")
        .grow(1.0)
        .min_w(0.0)
        .child(head)
        .child(score)
        .child(legend)
        .child(chart)
        .child(stats)
}

fn detail_panel(s: &State, page: &ComparePage, m: &Matchup, colors: [Color; 2], texts: [Color; 2], chart_h: f32) -> El {
    let lenses = row().gap(16.0).children([
        (CompareLens::Tape, "tape"),
        (CompareLens::Meet, "where they meet"),
        (CompareLens::Rhythm, "rhythm"),
    ].map(|(lens, label)| {
        nav_word(
            format!("compare/lens/{label}"),
            label,
            s.compare.lens == lens,
            theme::NAV_SM,
            move |s: &mut State, _: &mut rune::Tx| s.compare.lens = lens,
        )
    }));
    let head = row().w_full().items_end().justify_between().gap(12.0)
        .child(text("the details").font(theme::CAPTION).color(theme::dim()))
        .child(lenses);
    let body_h = (chart_h + 115.0).max(300.0);
    let body = match s.compare.lens {
        CompareLens::Tape => tape(s, m, colors, texts, body_h).key("compare/details/tape"),
        CompareLens::Meet => meet(s, m, page, body_h).key("compare/details/meet"),
        CompareLens::Rhythm => rhythm(m, colors, texts, body_h).key("compare/details/rhythm"),
    };
    col()
        .key("compare/details")
        .w(372.0)
        .min_w(0.0)
        .child(head)
        .child(col().key("compare/details/body").w_full().mt(12.0).child(body))
}

fn side_names(m: &Matchup, texts: [Color; 2], range: tt_core::pages::overview::Range) -> El {
    row()
        .w_full()
        .justify_between()
        .gap(12.0)
        .mb(7.0)
        .child(model_link(m.first.model.clone(), texts[0], range))
        .child(model_link(m.second.model.clone(), texts[1], range).align(Align::End))
}

fn open_model(s: &mut State, model: String, range: tt_core::pages::overview::Range) {
    s.models.range = range;
    s.open_card(model);
}

fn open_project(s: &mut State, project: String, range: tt_core::pages::overview::Range) {
    s.projects.range = range;
    s.open_project(project);
}

fn model_link(model: String, color: Color, range: tt_core::pages::overview::Range) -> El {
    let name = model.clone();
    text(model.clone())
        .key(format!("compare/model/{model}"))
        .font(theme::MONO_XS)
        .color(color)
        .max_w(164.0)
        .hover_brightness(1.35)
        .cursor(Cursor::Pointer)
        .role("link")
        .on_press(move |s: &mut State, _: &mut rune::Tx| open_model(s, name.clone(), range))
}

type TapeRow = (&'static str, Option<f64>, Option<f64>, fn(f64) -> String, bool);

fn tape(s: &State, m: &Matchup, colors: [Color; 2], texts: [Color; 2], body_h: f32) -> El {
    let a = &m.first;
    let b = &m.second;
    let rows: Vec<TapeRow> = vec![
        ("measured tokens", Some(a.tokens as f64), Some(b.tokens as f64), tokens, false),
        ("est. cost", a.cost_usd, b.cost_usd, |v| format::cost(Some(v)), true),
        ("calls", Some(a.calls as f64), Some(b.calls as f64), |v| format::grouped(v.round() as i64), false),
        ("tokens / call", a.tokens_per_call, b.tokens_per_call, tokens, false),
        ("cost / call", a.cost_per_call, b.cost_per_call, |v| format::cost(Some(v)), true),
        ("cache-served input", a.cache_served, b.cache_served, pct, false),
        ("active days", Some(a.active_days as f64), Some(b.active_days as f64), |v| format::grouped(v.round() as i64), false),
        ("longest streak", Some(a.longest_streak as f64), Some(b.longest_streak as f64), |v| format!("{}d", v.round() as i64), false),
    ];
    let mut body = col().w_full().h(body_h).justify_between().child(side_names(m, texts, s.compare.range));
    for (label, va, vb, f, lower) in rows {
        let (Some(x), Some(y)) = (va, vb) else {
            body = body.child(
                row().w_full().items_center().gap(14.0)
                    .child(text(label.to_string()).font(theme::LABEL).color(theme::dim()).w(118.0))
                    .child(text("not comparable").font(theme::MONO_XXS).color(theme::axis()).grow(1.0).align(Align::End)),
            );
            continue;
        };
        let max = x.abs().max(y.abs()).max(1e-9);
        let best = if lower { x <= y } else { x >= y };
        let bar = |ratio: f32, color: Color, outlined: bool| {
            el().h(8.0).w_frac(ratio.clamp(0.0, 1.0)).radius(4.0)
                .fill(if outlined { color.alpha(0.18) } else { color })
                .border(if outlined { 1.0 } else { 0.0 }, color)
                .drop_shadow(0.0, 0.0, 8.0, color.alpha(if outlined { 0.16 } else { 0.3 }))
        };
        body = body.child(
            row().key(format!("compare/tape/{label}")).w_full().items_center().gap(12.0)
                .child(text(label.to_string()).font(theme::LABEL).color(theme::dim()).w(118.0))
                .child(
                    row().grow(1.0).min_w(0.0).h(10.0).gap(4.0).items_center()
                        .child(row().grow(1.0).justify_end().child(bar((x.abs() / max) as f32 * (if best { 1.0 } else { 0.86 }), colors[0], false)))
                        .child(row().grow(1.0).child(bar((y.abs() / max) as f32 * (if !best { 1.0 } else { 0.86 }), colors[1], true))),
                )
                .child(
                    text(format!("{} · {}", f(x), f(y))).font(theme::MONO_XXS).color(theme::dim()).w(118.0).align(Align::End)
                        .hover_brightness(1.3),
                ),
        );
    }
    if a.estimated_tokens > 0 || b.estimated_tokens > 0 {
        let mut extra = Vec::new();
        if a.estimated_tokens > 0 { extra.push(format!("{} {}", a.model, tokens(a.estimated_tokens as f64))); }
        if b.estimated_tokens > 0 { extra.push(format!("{} {}", b.model, tokens(b.estimated_tokens as f64))); }
        body = body.child(
            text(format!("also app-estimated, not counted above: {}", extra.join(" · ")))
                .font(theme::MONO_XXS).color(theme::axis()).mt(12.0),
        );
    }
    body
}

fn project_color(colors: &ProjectColors, p: &PlaceShare) -> Color {
    colors.color(&p.project, p.paint.pin.as_deref(), p.paint.slot)
}

fn meet(s: &State, m: &Matchup, page: &ComparePage, body_h: f32) -> El {
    let colors = ProjectColors::new(m.places.pins.iter().map(String::as_str));
    let mut body = col().w_full().h(body_h).justify_between();
    if m.places.shared_projects.is_empty() {
        body = body.child(text("no shared named projects in this range").font(theme::CAPTION).color(theme::dim()).mb(14.0));
        let lead = |p: Option<&tt_core::pages::compare::ProjectPlace>, name: &str, who: Color| -> El {
            let (label, tokens, project) = p
                .map(|p| (p.name.clone(), format::tokens(p.tokens), Some(p.project.clone())))
                .unwrap_or_else(|| ("no named project".into(), "—".into(), None));
            let line = row().w_full().h(34.0).items_center().gap(10.0)
                .child(text(name.to_string()).font(theme::MONO_XXS).color(who).w(118.0))
                .child(text(label).font(theme::CAPTION).color(theme::text()).grow(1.0).min_w(0.0))
                .child(text(tokens).font(theme::MONO_XXS).color(theme::dim()));
            if let Some(project) = project {
                let range = s.compare.range;
                line.hover_fill(Color::WHITE.alpha(0.035)).cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State, _: &mut rune::Tx| open_project(s, project.clone(), range))
            } else {
                line
            }
        };
        body = body.child(lead(m.places.first_project.as_ref(), &m.first.model, theme::dim()));
        body = body.child(lead(m.places.second_project.as_ref(), &m.second.model, theme::dim()));
    } else {
        for p in m.places.shared_projects.iter().take(4) {
            let pc = project_color(&colors, p);
            let total = (p.first_tokens + p.second_tokens).max(1);
            let fa = p.first_tokens as f32 / total as f32;
            let fb = p.second_tokens as f32 / total as f32;
            let c1 = color_from_model(page, &m.first.model, 0);
            let c2 = color_from_model(page, &m.second.model, 1);
            body = body.child(
                row().key(format!("compare/meet/{}", p.project)).w_full().h(42.0).items_center().gap(11.0)
                    .hover_fill(Color::WHITE.alpha(0.035))
                    .cursor(Cursor::Pointer)
                    .on_press({
                        let project = p.project.clone();
                        let range = s.compare.range;
                        move |s: &mut State, _: &mut rune::Tx| open_project(s, project.clone(), range)
                    })
                    .child(el().size(6.0, 6.0).radius(3.0).fill(pc).drop_shadow(0.0, 0.0, 7.0, pc))
                    .child(text(p.name.clone()).font(theme::CAPTION).color(theme::text()).grow(1.0).min_w(0.0))
                    .child(
                        row().w(102.0).h(7.0).radius(4.0).fill(Color::WHITE.alpha(0.035)).clip_x()
                            .child(el().w(102.0 * fa).h_full().fill(c1))
                            .child(el().w(102.0 * fb).h_full().fill(c2.alpha(0.18)).border(1.0, c2)),
                    )
                    .child(text(tokens(total as f64)).font(theme::MONO_XXS).color(theme::dim()).w(58.0).align(Align::End)),
            );
        }
        if m.places.shared_projects.len() > 4 {
            body = body.child(text(format!("+{} more shared {}", m.places.shared_projects.len() - 4, if m.places.shared_projects.len() - 4 == 1 { "project" } else { "projects" })).font(theme::MONO_XXS).color(theme::axis()).mt(4.0));
        }
    }
    if !m.places.shared_harnesses.is_empty() {
        body = body.child(text("shared harnesses").font(theme::MONO_XXS).color(theme::axis()).mt(20.0).mb(7.0));
        for h in m.places.shared_harnesses.iter().take(4) {
            let sc = theme::source_color(&h.name);
            body = body.child(
                row().key(format!("compare/meet/harness/{}", h.name)).w_full().h(34.0).items_center().gap(10.0)
                    .child(el().size(7.0, 7.0).radius(3.5).fill(sc).drop_shadow(0.0, 0.0, 7.0, sc))
                    .child(text(theme::source_label(&h.name).to_string()).font(theme::CAPTION).color(theme::text()).grow(1.0))
                    .child(text(format::tokens(h.tokens)).font(theme::MONO_XXS).color(theme::dim())),
            );
        }
    } else {
        body = body.child(text("no shared harnesses in this range").font(theme::LABEL).color(theme::axis()).mt(18.0));
    }
    body
}

fn color_from_model(page: &ComparePage, model: &str, _side: usize) -> Color {
    let tints = marks::Tints::new(page.catalog.iter().map(|c| c.model.as_str()));
    tints.color(model)
}

fn hour_strip(side: &Side, color: Color, text_color: Color) -> El {
    let max = side.local_hours.iter().copied().max().unwrap_or(0).max(1) as f32;
    let mut strip = row().w_full().gap(2.0).mt(8.0).h(15.0);
    for h in &side.local_hours {
        let ratio = (*h as f32 / max).clamp(0.0, 1.0);
        strip = strip.child(
            el().grow(1.0).min_w(0.0).h(15.0).radius(2.0)
                .fill(color.alpha(0.1 + 0.88 * ratio))
                .drop_shadow(0.0, 0.0, 7.0, color.alpha(0.35 * ratio)),
        );
    }
    let busiest = side.busiest_hour.map(|h| format!("{h:02}:00 busiest · local")).unwrap_or_else(|| "local hours".into());
    col().w_full()
        .child(
            row().w_full().justify_between().items_baseline()
                .child(text(side.model.clone()).font(theme::CAPTION).color(text_color))
                .child(text(busiest).font(theme::MONO_XXS).color(theme::axis())),
        )
        .child(strip)
}

fn speed_row(label: &str, pair: Option<&SpeedPair>, fmt: fn(f64) -> String, colors: [Color; 2]) -> Option<El> {
    let p = pair?;
    Some(
        row().key(format!("compare/speed/{label}")).w_full().h(34.0).items_center().gap(8.0)
            .child(
                col().w(92.0)
                    .child(text(label.to_string()).font(theme::MONO_XXS).color(theme::axis()))
                    .child(text(format!("n {} / {}", format::grouped(p.first_calls), format::grouped(p.second_calls))).font(theme::MONO_XXS).color(theme::axis().alpha(0.7)).mt(2.0)),
            )
            .child(text(p.first.map(fmt).unwrap_or_else(|| "—".into())).font(theme::MONO_XXS).color(if p.leader == Some(0) { colors[0] } else { theme::dim() }).grow(1.0).align(Align::End))
            .child(text(p.second.map(fmt).unwrap_or_else(|| "—".into())).font(theme::MONO_XXS).color(if p.leader == Some(1) { colors[1] } else { theme::dim() }).grow(1.0).align(Align::End)),
    )
}

fn rhythm(m: &Matchup, colors: [Color; 2], texts: [Color; 2], body_h: f32) -> El {
    let mut body = col().w_full().h(body_h).justify_between();
    body = body.child(hour_strip(&m.first, colors[0], texts[0]));
    body = body.child(hour_strip(&m.second, colors[1], texts[1]).mt(16.0));
    let mut speed = col().w_full().mt(18.0);
    let mut any = false;
    if let Some(r) = speed_row("avg response", m.speed.response_ms.as_ref(), millis, colors) { speed = speed.child(r); any = true; }
    if let Some(r) = speed_row("first token", m.speed.ttft_ms.as_ref(), millis, colors) { speed = speed.child(r); any = true; }
    if let Some(r) = speed_row("output", m.speed.output_tps.as_ref(), tps, colors) { speed = speed.child(r); any = true; }
    if let Some(r) = speed_row("generation", m.speed.generation_tps.as_ref(), tps, colors) { speed = speed.child(r); any = true; }
    if any {
        body = body.child(speed);
    } else {
        body = body.child(text("no reported timing in this range").font(theme::LABEL).color(theme::axis()).mt(18.0));
    }
    body
}
