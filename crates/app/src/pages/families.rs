//! Families: the range's leaders, a joined share of the chosen measure, and
//! one table whose rows open onto their models. A family's name, its share and
//! its row's "card →" all open its card.

use rune::{Align, Anim, Color, Cursor, Cx, El, GridTrack, Transition, col, el, row, text};
use tt_core::pages::families::{FamiliesPage, FamilyRow};
use tt_core::pages::family::Measure;
use tt_core::pages::overview::Range;

use crate::format;
use crate::pages::models::range_text;
use crate::pages::overview::waiting;
use crate::shell::{figure, nav_word, page_caption, page_head, page_title, rise, roomy};
use crate::state::{MODEL_RANGES, Measure as UiMeasure, State};
use crate::theme::{self, GUTTER};
use crate::aurora::Palette;
use crate::widgets::columns;
use crate::widgets::family_chart;
use crate::widgets::marks;

pub fn value(r: &FamilyRow, m: Measure) -> f64 {
    match m {
        Measure::Tokens => r.tokens as f64,
        Measure::Cost => r.cost_usd.unwrap_or(0.0),
        Measure::Calls => r.calls as f64,
    }
}

fn ui_measure(m: UiMeasure) -> Measure {
    match m {
        UiMeasure::Tokens => Measure::Tokens,
        UiMeasure::Cost => Measure::Cost,
        UiMeasure::Calls => Measure::Calls,
    }
}

pub fn show(v: f64, m: Measure) -> String {
    match m {
        Measure::Tokens => format::tokens(v as i64),
        Measure::Cost => format::cost(Some(v)),
        Measure::Calls => format::grouped(v as i64),
    }
}

pub fn sorted(page: &FamiliesPage, m: Measure) -> Vec<&FamilyRow> {
    let mut rows: Vec<&FamilyRow> = page.rows.iter().collect();
    rows.sort_by(|a, b| {
        a.is_other
            .cmp(&b.is_other)
            .then(value(b, m).total_cmp(&value(a, m)))
            .then(b.tokens.cmp(&a.tokens))
            .then_with(|| a.family.cmp(&b.family))
    });
    rows
}

fn pure_sorted<'a>(rows: &[&'a FamilyRow], m: Measure) -> Vec<&'a FamilyRow> {
    let mut out = rows.to_vec();
    out.sort_by(|a, b| {
        value(b, m)
            .total_cmp(&value(a, m))
            .then(b.tokens.cmp(&a.tokens))
            .then_with(|| a.family.cmp(&b.family))
    });
    out
}

pub fn figures(page: &FamiliesPage, ui_m: UiMeasure) -> Vec<(String, f64)> {
    let m = ui_measure(ui_m);
    let rows = sorted(page, m);
    let total: f64 = rows.iter().map(|r| value(r, m)).sum();
    let avg = if page.active_days > 0 {
        page.tokens as f64 / page.active_days as f64
    } else {
        0.0
    };
    let top = rows
        .iter()
        .find(|r| !r.is_other)
        .map(|r| value(r, m))
        .unwrap_or(0.0);
    let mut f = vec![
        ("families/stat/cost".into(), page.cost_usd.unwrap_or(0.0)),
        ("families/stat/avg".into(), avg),
        (
            "families/stat/top-share".into(),
            if total > 0.0 { top / total } else { 0.0 },
        ),
    ];
    f.extend(
        rows.iter()
            .map(|r| (format!("families/share/{}", r.family), value(r, m))),
    );
    f
}

/// The colours behind a family page: the open card's, or the list's leaders.
pub fn palette(s: &State) -> Option<Palette> {
    if s.page != crate::state::Page::Families {
        return None;
    }
    if s.families.card.is_some() {
        let card = s.families.card_page()?;
        return Palette::families([(card.family.as_str(), card.color_rank)]);
    }
    let page = s.families.page.as_deref()?;
    let m = ui_measure(s.families.measure);
    let rows = sorted(page, m);
    Palette::families(
        rows.iter().filter(|r| !r.is_other && value(r, m) > 0.0).map(|r| (r.family.as_str(), r.color_rank)),
    )
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let Some(page) = s.families.page.as_deref() else {
        return waiting(s);
    };
    let m = ui_measure(s.families.measure);
    let rows = sorted(page, m);
    let total: f64 = rows.iter().map(|r| value(r, m)).sum();
    let models: usize = page.rows.iter().map(|r| r.models.len()).sum();

    col()
        .key("families")
        .w_full()
        .child(rise(head(s, page, roomy(cx), rows.len(), models), 0))
        .child(rise(stats(s, page, &rows, total, m), 1))
        .child(rise(shares(s, &rows, total, m), 2))
        .child(rise(table(s, &rows, total, m), 3))
}

fn head(s: &State, page: &FamiliesPage, roomy: bool, count: usize, models: usize) -> El {
    let metrics = row().gap(10.0).children(UiMeasure::ALL.map(|choice| {
        nav_word(
            format!("families/measure/{}", choice.label()),
            choice.label(),
            s.families.measure == choice,
            theme::NAV_SM,
            move |s: &mut State, _tx: &mut rune::Tx| s.set_families_measure(choice),
        )
    }));
    let ranges = row().gap(10.0).children(MODEL_RANGES.map(|r| {
        nav_word(
            format!("families/range/{}", r.label()),
            r.label(),
            s.families.range == r,
            theme::NAV_SM,
            move |s: &mut State, _: &mut rune::Tx| {
                s.set_families_range(r);
            },
        )
    }));
    let sub = format!(
        "{} families · {} models · {} calls · {}",
        count,
        models,
        format::grouped(page.calls),
        range_text(page.range)
    );
    let switches = row().gap(36.0).child(metrics).child(ranges);
    page_head("families", page_title("families"), page_caption(sub), Some(switches), roomy)
}

/// Makes `e` a link to `family`'s card.
fn opens(e: El, family: &str) -> El {
    let name = family.to_string();
    e.cursor(Cursor::Pointer)
        .role("link")
        .label(format!("open the {family} card"))
        .on_press(move |s: &mut State, _: &mut rune::Tx| s.open_family(name.clone()))
}

/// A headline family's name, which opens its card.
fn stat_name(key: &str, family: Option<&FamilyRow>, color: Color) -> El {
    let name = text(family.map(|r| r.family.clone()).unwrap_or_else(|| "—".into()))
        .key(format!("families/stat/{key}"))
        .font(theme::SMALL_STAT)
        .color(color);
    match family {
        Some(r) => opens(name.hover_brightness(1.3), &r.family),
        None => name,
    }
}

fn stat(key: &str, label: &str, shown: String, settled: String, color: Color) -> El {
    col()
        .child(figure(key, shown, settled, theme::SMALL_STAT, color))
        .child(
            text(label.to_string())
                .font(theme::LABEL)
                .color(theme::dim())
                .mt(9.0),
        )
}

fn stats(s: &State, page: &FamiliesPage, rows: &[&FamilyRow], total: f64, m: Measure) -> El {
    let top = rows.iter().find(|r| !r.is_other);
    let costly = rows.iter().filter(|r| r.cost_usd.is_some()).max_by(|a, b| {
        a.cost_usd
            .unwrap_or(0.0)
            .total_cmp(&b.cost_usd.unwrap_or(0.0))
    });
    let newest = rows
        .iter()
        .filter(|r| !r.is_other)
        .max_by(|a, b| a.first_date.cmp(&b.first_date));
    let top_val = top.map(|r| value(r, m)).unwrap_or(0.0);
    let top_share = if total > 0.0 {
        top_val / total * 100.0
    } else {
        0.0
    };
    let top_share_shown = format!("{:.1}%", s.counted("families/stat/top-share", top_share));
    let top_share_settled = format!("{:.1}%", top_share);
    let avg = if page.active_days > 0 {
        page.tokens as f64 / page.active_days as f64
    } else {
        0.0
    };
    let cost = page.cost_usd.unwrap_or(0.0);
    let per_m = if page.tokens > 0 {
        cost / page.tokens as f64 * 1_000_000.0
    } else {
        0.0
    };
    let cost_label = if page.cost_usd.is_some() {
        format!("est. cost · {}/M", format::cost(Some(per_m)))
    } else {
        "est. cost · not priced".into()
    };
    let top_color = top
        .map(|r| theme::family_color(&r.family, r.color_rank))
        .unwrap_or(theme::dim());
    let costly_color = costly
        .map(|r| theme::family_color(&r.family, r.color_rank))
        .unwrap_or(theme::dim());
    let newest_color = newest
        .map(|r| theme::family_color(&r.family, r.color_rank))
        .unwrap_or(theme::dim());

    row()
        .key("families/stats")
        .w_full()
        .px(GUTTER)
        .pt(40.0)
        .justify_between()
        .items_end()
        .gap(32.0)
        .child(
            col()
                .child(
                    row()
                        .items_center()
                        .gap(10.0)
                        .child(
                            el().size(9.0, 9.0)
                                .radius(4.5)
                                .fill(top_color)
                                .shadow(0.0, 8.0, top_color),
                        )
                        .child(stat_name("top", top.copied(), top_color)),
                )
                .child(
                    row()
                        .gap(8.0)
                        .mt(9.0)
                        .child(text("top family ·").font(theme::LABEL).color(theme::dim()))
                        .child(figure(
                            "families/stat/top-share",
                            top_share_shown,
                            top_share_settled,
                            theme::LABEL,
                            theme::dim(),
                        )),
                ),
        )
        .child(
            col()
                .child(stat_name("costly", costly.copied(), costly_color))
                .child(
                    text(format!(
                        "costliest · {}",
                        costly
                            .and_then(|r| r.cost_usd)
                            .map(|c| format::cost(Some(c)))
                            .unwrap_or_else(|| "—".into())
                    ))
                    .font(theme::LABEL)
                    .color(theme::dim())
                    .mt(9.0),
                ),
        )
        .child(stat(
            "families/stat/cost",
            &cost_label,
            format::cost(Some(s.counted("families/stat/cost", cost))),
            format::cost(page.cost_usd),
            theme::bright(),
        ))
        .child(stat(
            "families/stat/avg",
            &format!("tokens a day · {} active days", page.active_days),
            format::tokens(s.counted("families/stat/avg", avg) as i64),
            format::tokens(avg as i64),
            theme::bright(),
        ))
        .child(
            col()
                .child(stat_name("newest", newest.copied(), newest_color))
                .child(
                    text(format!(
                        "newest family · since {}",
                        newest
                            .and_then(|r| r.first_date.as_deref())
                            .map(format::short_date)
                            .unwrap_or_else(|| "—".into())
                    ))
                    .font(theme::LABEL)
                    .color(theme::dim())
                    .mt(9.0),
                ),
        )
}

fn display_pct(v: f64, total: f64) -> String {
    if total <= 0.0 || v <= 0.0 {
        "0%".into()
    } else if v / total < 0.005 {
        "<1%".into()
    } else {
        format!("{:.0}%", v / total * 100.0)
    }
}

struct Segment<'a> {
    name: String,
    rows: Vec<&'a FamilyRow>,
    value: f64,
    more: bool,
}

fn segments<'a>(rows: &[&'a FamilyRow], m: Measure) -> Vec<Segment<'a>> {
    let ordered = pure_sorted(rows, m);
    let mut out: Vec<Segment> = ordered
        .iter()
        .take(8)
        .map(|r| Segment {
            name: r.family.clone(),
            rows: vec![*r],
            value: value(r, m),
            more: false,
        })
        .collect();
    if ordered.len() > 8 {
        let rest = &ordered[8..];
        out.push(Segment {
            name: format!("{} more", rest.len()),
            value: rest.iter().map(|r| value(r, m)).sum(),
            rows: rest.to_vec(),
            more: true,
        });
    }
    out.retain(|s| s.value > 0.0);
    out
}

const SHARE_BAR_H: f32 = 46.0;
const SHARE_TIP_W: f32 = 224.0;
const SHARE_TIP_GAP: f32 = 12.0;

fn shares(s: &State, rows: &[&FamilyRow], total: f64, m: Measure) -> El {
    let segs = segments(rows, m);
    let word = match m {
        Measure::Tokens => "tokens",
        Measure::Cost => "spend",
        Measure::Calls => "calls",
    };
    let shown: Vec<f64> = segs
        .iter()
        .map(|seg| {
            seg.rows
                .iter()
                .map(|r| s.counted(&format!("families/share/{}", r.family), value(r, m)))
                .sum()
        })
        .collect();
    let shown_total: f64 = shown.iter().sum();
    let arrival = s.arrival_progress();
    let displayed = |i: usize| if shown_total > 0.0 { shown[i] / shown_total * arrival } else { 0.0 };
    let heading = row()
        .items_center()
        .gap(14.0)
        .child(
            text(format!(
                "who gets your {}",
                match m {
                    Measure::Cost => "spend",
                    _ => word,
                }
            ))
            .font(theme::CAPTION)
            .color(theme::dim()),
        )
        .child(
            text(format!(
                "· {}",
                range_text(
                    s.families
                        .page
                        .as_ref()
                        .map(|p| p.range)
                        .unwrap_or(Range::All)
                )
            ))
            .font(theme::LABEL)
            .color(theme::mute()),
        );
    let bar = row()
        .key("families/share/bar")
        .w_full()
        .h(SHARE_BAR_H)
        .radius(8.0)
        .clip_rounded(8.0)
        .fill(Color::WHITE.alpha(0.04))
        .children(segs.iter().enumerate().map(|(i, seg)| {
            let first = seg.rows[0];
            let color = theme::family_color(&first.family, first.color_rank);
            let fill = if seg.rows.len() == 1 {
                marks::family_fill(el(), &first.family, first.color_rank)
            } else {
                el().fill(Color::WHITE.alpha(0.08))
            };
            let dim = s
                .families
                .share_hover
                .as_ref()
                .is_some_and(|h| h != &seg.name);
            let label = if seg.value / total.max(1.0) > 0.04 {
                seg.name.clone()
            } else {
                String::new()
            };
            let key = if seg.more { "more".to_string() } else { seg.name.clone() };
            let fill = if seg.more { fill } else { opens(fill, &seg.name) };
            fill.key(format!("families/share/seg/{key}"))
                .h(SHARE_BAR_H)
                .w_frac(displayed(i) as f32)
                .min_w(0.0)
                .clip_x()
                .items_center()
                .frame_motion(Anim::INSTANT)
                .transition(Transition::none())
                .opacity(if dim { 0.35 } else { 1.0 })
                .on_hover_change({
                    let name = seg.name.clone();
                    move |s: &mut State, inside, _| {
                        if inside {
                            s.families.share_hover = Some(name.clone());
                        } else if s.families.share_hover.as_deref() == Some(name.as_str()) {
                            s.families.share_hover = None;
                        }
                    }
                })
                .child(
                    text(label)
                        .font(theme::LABEL)
                        .color(if seg.more { theme::soft() } else { theme::ink_on(color) })
                        .ml(10.0)
                        .mr(10.0)
                        .min_w(0.0)
                        .truncate()
                        .frame_motion(Anim::INSTANT),
                )
        }));

    let labels = row()
        .w_full()
        .justify_between()
        .items_start()
        .gap(18.0)
        .mt(24.0)
        .children(segs.iter().enumerate().map(|(i, seg)| {
            let first = seg.rows[0];
            let c = theme::family_color(&first.family, first.color_rank);
            let shown_value = shown[i];
            let dim = s
                .families
                .share_hover
                .as_ref()
                .is_some_and(|h| h != &seg.name);
            let key = if seg.more { "more".to_string() } else { seg.name.clone() };
            let label = if seg.more { col() } else { opens(col(), &seg.name) };
            label
                .key(format!("families/share/label/{key}"))
                .min_w(0.0)
                .transition(Transition::none())
                .opacity(if dim { 0.4 } else { 1.0 })
                .on_hover_change({
                    let name = seg.name.clone();
                    move |s: &mut State, inside, _| {
                        if inside {
                            s.families.share_hover = Some(name.clone());
                        } else if s.families.share_hover.as_deref() == Some(name.as_str()) {
                            s.families.share_hover = None;
                        }
                    }
                })
                .child(
                    text(display_pct(displayed(i), 1.0))
                        .font(theme::RING_NUM)
                        .color(theme::bright())
                        .text_shadow(0.0, 0.0, 22.0, c),
                )
                .child(
                    row()
                        .items_center()
                        .gap(7.0)
                        .mt(9.0)
                        .child(
                            el().size(7.0, 7.0)
                                .radius(3.5)
                                .fill(c)
                                .shadow(0.0, 8.0, c),
                        )
                        .child(
                            text(seg.name.clone())
                                .font(theme::CAPTION)
                                .color(theme::family_text(&first.family, first.color_rank))
                                .truncate(),
                        ),
                )
                .child(
                    text(show(shown_value, m))
                        .font(theme::MONO_SM)
                        .color(theme::mute())
                        .mt(6.0),
                )
        }));

    let mut stage = col()
        .key("families/share/stage")
        .w_full()
        .mt(20.0)
        .child(bar);
    if let Some(i) = s.families.share_hover.as_deref().and_then(|name| segs.iter().position(|x| x.name == name)) {
        let seg = &segs[i];
        let first = seg.rows[0];
        let models: usize = seg.rows.iter().map(|r| r.models.len()).sum();
        let tokens: i64 = seg.rows.iter().map(|r| r.tokens).sum();
        let calls: i64 = seg.rows.iter().map(|r| r.calls).sum();
        let cost = seg.rows.iter().fold(None, |acc, r| match (acc, r.cost_usd) {
            (Some(a), Some(b)) => Some(a + b),
            (None, Some(b)) => Some(b),
            (a, None) => a,
        });
        let name = if seg.more {
            format!("{} more {}", seg.rows.len(), if seg.rows.len() == 1 { "family" } else { "families" })
        } else {
            seg.name.clone()
        };
        let name_color = if seg.more { theme::text() } else { theme::family_text(&first.family, first.color_rank) };
        let share_word = match m {
            Measure::Tokens => "tokens",
            Measure::Cost => "est. cost",
            Measure::Calls => "calls",
        };
        let stat = |label: &str, value: String| {
            row()
                .justify_between()
                .gap(24.0)
                .child(text(label.to_string()).font(theme::LABEL).color(theme::figure()))
                .child(text(value).font(theme::MONO_SM).color(theme::text()))
        };
        let tip = columns::tip("families/share", SHARE_TIP_W)
            .inert()
            .child(
                row()
                    .gap(8.0)
                    .child(text(name).font(theme::LABEL).color(name_color))
                    .child(
                        text(format!("· {} model{}", models, if models == 1 { "" } else { "s" }))
                            .font(theme::LABEL)
                            .color(theme::dim()),
                    ),
            )
            .child(
                row()
                    .items_end()
                    .gap(8.0)
                    .mt(5.0)
                    .mb(8.0)
                    .child(text(display_pct(seg.value, total)).font(theme::SMALL_STAT).color(theme::bright()))
                    .child(text(format!("of {share_word}")).font(theme::CAPTION).color(theme::dim()).mb(2.0)),
            )
            .child(
                col()
                    .gap(5.0)
                    .child(stat("tokens", format::tokens_exact(tokens)))
                    .child(stat("est. cost", format::cost(cost)))
                    .child(stat("calls", format::grouped(calls))),
            );
        let start = segs[..i].iter().map(|x| x.value).sum::<f64>() / total.max(1.0);
        let mid = (start + seg.value / total.max(1.0) / 2.0) as f32;
        let tip = if mid > 0.60 {
            tip.pin(None, None, None, Some(SHARE_BAR_H + SHARE_TIP_GAP))
                .right_frac((1.0 - mid - 0.06).max(0.0))
        } else {
            tip.pin(None, None, None, Some(SHARE_BAR_H + SHARE_TIP_GAP))
                .left_frac((mid - 0.06).max(0.0))
        };
        stage = stage.child(tip);
    }

    col()
        .key("families/share")
        .w_full()
        .px(GUTTER)
        .pt(42.0)
        .child(heading)
        .child(stage)
        .child(labels)
}

fn table(s: &State, rows: &[&FamilyRow], total: f64, m: Measure) -> El {
    let cols = [2.5, 1.35, 0.75, 0.8, 0.7, 1.45, 0.6, 0.25].map(|w| GridTrack::new(0.0, w));
    let head = row()
        .grid_columns(&cols)
        .px(10.0)
        .pb(10.0)
        .child(text("family").font(theme::LABEL).color(theme::axis()))
        .child(
            text(match m {
                Measure::Tokens => "tokens over time",
                Measure::Cost => "spend over time",
                Measure::Calls => "calls over time",
            })
            .font(theme::LABEL)
            .color(theme::axis()),
        )
        .child(
            text("tokens")
                .font(theme::LABEL)
                .color(theme::axis())
                .w_full()
                .align(Align::End),
        )
        .child(
            text("est. cost")
                .font(theme::LABEL)
                .color(theme::axis())
                .w_full()
                .align(Align::End),
        )
        .child(
            text("calls")
                .font(theme::LABEL)
                .color(theme::axis())
                .w_full()
                .align(Align::End),
        )
        .child(
            text("share")
                .font(theme::LABEL)
                .color(theme::axis())
                .w_full()
                .align(Align::End),
        )
        .child(text("").font(theme::LABEL))
        .child(text("").font(theme::LABEL));

    let mut body = col().w_full();
    for (i, r) in rows.iter().enumerate() {
        let is_open = s.families.open.contains(&r.family);
        let c = theme::family_color(&r.family, r.color_rank);
        let tc = theme::family_text(&r.family, r.color_rank);
        let row_el = row()
            .key(format!("families/row/{}", r.family))
            .grid_columns(&cols)
            .items_center()
            .px(10.0)
            .py(12.0)
            .radius(14.0)
            .hover_fill(Color::WHITE.alpha(0.035))
            .cursor(Cursor::Pointer)
            .on_press({
                let name = r.family.clone();
                move |s: &mut State, _: &mut rune::Tx| {
                    if !s.families.open.remove(&name) {
                        s.families.open.insert(name.clone());
                    }
                }
            })
            .child(
                row()
                    .items_center()
                    .gap(12.0)
                    .min_w(0.0)
                    .child(if r.is_other {
                        el().size(22.0, 22.0)
                            .center()
                            .child(el().size(7.0, 7.0).radius(3.5).fill(c))
                    } else {
                        marks::rank_tile(i + 1, &r.family, r.color_rank)
                    })
                    .child(
                        col()
                            .min_w(0.0)
                            .child(
                                row()
                                    .items_end()
                                    .gap(10.0)
                                    .child(opens(
                                        text(r.family.clone())
                                            .key(format!("families/name/{}", r.family))
                                            .font(theme::BODY)
                                            .color(tc)
                                            .hover_brightness(1.5),
                                        &r.family,
                                    ))
                                    .child(
                                        text(format!(
                                            "{} model{}",
                                            r.models.len(),
                                            if r.models.len() == 1 { "" } else { "s" }
                                        ))
                                        .font(theme::LABEL)
                                        .color(theme::mute()),
                                    ),
                            )
                            .child(
                                text(format!(
                                    "since {} · {}",
                                    r.first_date
                                        .as_deref()
                                        .map(format::short_date)
                                        .unwrap_or_else(|| "—".into()),
                                    r.models.first().map(|x| x.model.as_str()).unwrap_or("—")
                                ))
                                .font(theme::MONO_XS)
                                .color(theme::mute())
                                .mt(6.0)
                                .truncate(),
                            ),
                    ),
            )
            .child(trend(r, m, c))
            .child(
                text(format::tokens(r.tokens))
                    .font(theme::MONO_CELL)
                    .color(theme::bright())
                    .align(Align::End),
            )
            .child(
                text(format::cost(r.cost_usd))
                    .font(theme::MONO_SM)
                    .color(theme::soft())
                    .align(Align::End),
            )
            .child(
                text(format::grouped(r.calls))
                    .font(theme::MONO_SM)
                    .color(theme::soft())
                    .align(Align::End),
            )
            .child(
                row()
                    .w_full()
                    .min_w(0.0)
                    .pl(26.0)
                    .items_center()
                    .gap(10.0)
                    .child(
                        el().grow(1.0)
                            .min_w(0.0)
                            .h(5.0)
                            .radius(2.5)
                            .fill(Color::WHITE.alpha(0.06))
                            .child(
                                el().h(5.0)
                                    .radius(2.5)
                                    .w_frac((value(r, m) / total.max(1.0)) as f32)
                                    .linear_gradient(0.0, [(0.0, c.alpha(0.8)), (1.0, c)]),
                            ),
                    )
                    .child(
                        text(display_pct(value(r, m), total))
                            .font(theme::MONO_SM)
                            .color(theme::soft())
                            .w(42.0)
                            .align(Align::End),
                    ),
            )
            .child(
                row().w_full().justify_end().child(opens(
                    text("card →")
                        .key(format!("families/open/{}", r.family))
                        .font(theme::CAPTION)
                        .color(tc)
                        .hover_brightness(1.5),
                    &r.family,
                )),
            )
            .child(
                text(if is_open { "▴" } else { "▾" })
                    .font(theme::LABEL)
                    .color(theme::dim())
                    .align(Align::End),
            );
        body = body.child(row_el);
        if is_open {
            body = body.child(lineage(s, r, m, total, c, tc));
        }
    }
    col()
        .key("families/table")
        .w_full()
        .px(42.0)
        .pt(42.0)
        .pb(60.0)
        .child(head)
        .child(body)
}

fn trend(r: &FamilyRow, m: Measure, color: Color) -> El {
    let vals: Vec<f64> = r.days.iter().map(|d| d.measure(m)).collect();
    let max = vals.iter().copied().fold(0.0, f64::max).max(1.0);
    let n = vals.len().max(2);
    let mut path = rune::Path::new();
    for (i, v) in vals.iter().enumerate() {
        let p = [
            (i as f32) / (n - 1) as f32 * 150.0,
            26.0 - (v / max) as f32 * 24.0,
        ];
        path = if i == 0 {
            path.move_to(p)
        } else {
            path.line_to(p)
        };
    }
    el().w(150.0).h(28.0).child(
        rune::canvas(
            rune::Shape::new()
                .stroke_path(&path, 1.4, rune::LineCap::Round, color)
                .view_box(150.0, 28.0),
        )
        .w(150.0)
        .h(28.0)
        .drop_shadow(0.0, 0.0, 3.0, color),
    )
}

fn lineage(
    s: &State,
    r: &FamilyRow,
    m: Measure,
    _total: f64,
    color: Color,
    text_color: Color,
) -> El {
    let models = &r.models;
    let max_strip = models
        .iter()
        .map(family_chart::strip_max)
        .fold(0.0, f32::max);
    let head_cols = [2.0, 1.8, 1.2, 0.7, 0.7, 0.45, 0.7].map(|w| GridTrack::new(0.0, w));
    let mut box_el = col()
        .key(format!("families/lineage/{}", r.family))
        .pt(10.0)
        .pb(18.0)
        .pl(56.0)
        .pr(10.0);
    let hover = s.families.strip_hover.as_ref().and_then(|(name, k)| {
        r.models
            .iter()
            .find(|m| &m.model == name)
            .and_then(|m| family_chart::bucket_text(m, *k))
    });
    let mut story = row().gap(12.0).child(
        text(format!(
            "first used {} · {} models",
            r.first_date
                .as_deref()
                .map(format::short_date)
                .unwrap_or_else(|| "—".into()),
            models.len()
        ))
        .font(theme::LABEL)
        .color(theme::dim()),
    );
    if let Some(h) = hover {
        story = story.child(text(h).font(theme::LABEL).color(theme::soft()));
    }
    box_el = box_el.child(story.w_full().items_center().pb(12.0));
    box_el = box_el.child(
        row()
            .grid_columns(&head_cols)
            .px(10.0)
            .pb(8.0)
            .child(text("model").font(theme::LABEL).color(theme::axis()))
            .child(text("activity").font(theme::LABEL).color(theme::axis()))
            .child(text("harnesses").font(theme::LABEL).color(theme::axis()))
            .child(
                text("tokens")
                    .font(theme::LABEL)
                    .color(theme::axis())
                    .align(Align::End),
            )
            .child(
                text("est. cost")
                    .font(theme::LABEL)
                    .color(theme::axis())
                    .align(Align::End),
            )
            .child(
                text("share")
                    .font(theme::LABEL)
                    .color(theme::axis())
                    .align(Align::End),
            )
            .child(
                text("last used")
                    .font(theme::LABEL)
                    .color(theme::axis())
                    .align(Align::End),
            ),
    );
    let fam_total = value(r, m).max(1.0);
    for model in models {
        let share = match m {
            Measure::Tokens => model.tokens as f64,
            Measure::Cost => model.cost_usd.unwrap_or(0.0),
            Measure::Calls => model.calls as f64,
        } / fam_total;
        box_el = box_el.child(
            row()
                .key(format!("families/model/{}", model.model))
                .grid_columns(&head_cols)
                .items_center()
                .px(10.0)
                .py(9.0)
                .radius(10.0)
                .hover_fill(Color::WHITE.alpha(0.035))
                .cursor(Cursor::Pointer)
                .on_press({
                    let name = model.model.clone();
                    move |s: &mut State, _: &mut rune::Tx| s.open_card(name.clone())
                })
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .min_w(0.0)
                        .child(
                            text(model.model.clone())
                                .font(theme::CAPTION)
                                .color(text_color)
                                .truncate(),
                        )

                )
                .child(family_chart::strip(
                    model,
                    max_strip,
                    color,
                    &format!("families/strip/{}/{}", r.family, model.model),
                ))
                .child(
                    text(
                        model
                            .harnesses
                            .iter()
                            .map(|h| theme::source_label(&h.source))
                            .collect::<Vec<_>>()
                            .join(" · "),
                    )
                    .font(theme::LABEL)
                    .color(theme::dim())
                    .truncate(),
                )
                .child(
                    text(format::tokens(model.tokens))
                        .font(theme::MONO_SM)
                        .color(theme::bright())
                        .align(Align::End),
                )
                .child(
                    text(format::cost(model.cost_usd))
                        .font(theme::MONO_SM)
                        .color(theme::soft())
                        .align(Align::End),
                )
                .child(
                    text(display_pct(share, 1.0))
                        .font(theme::MONO_SM)
                        .color(theme::soft())
                        .align(Align::End),
                )
                .child(
                    text(
                        model
                            .last_ts
                            .map(|t| format::ago(t, jiff::Timestamp::now().as_millisecond()))
                            .unwrap_or_default(),
                    )
                    .font(theme::LABEL)
                    .color(theme::dim())
                    .align(Align::End),
                ),
        );
    }
    box_el
}
