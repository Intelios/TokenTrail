//! WackCode: the usage ledger's own page. The headline and breakdowns measure
//! purposes, modes, models, providers and projects for the selected range;
//! the daily chart stacks purposes and isolates one on click. Chats remain a
//! full virtualized history, and an open chat loads its whole call timeline.

use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::f32::consts::PI;
use std::hash::{Hash, Hasher};

use rune::{
    Align, Anim, Color, Cursor, Cx, Edge, El, GridTrack, GrowthSpec, LineCap, ScrollSpec, Shape,
    Transition, canvas, col, el, row, text,
};
use tt_core::pages::Column;
use tt_core::pages::wackcode::{WackCodeCall, WackCodeChat, WackCodePage, WackCodeProject, WackCodeShare};

use crate::format;
use crate::motion;
use crate::pages::models::range_text;
use crate::pages::overview::waiting;
use crate::shell::{dot, figure, nav_word, rise};
use crate::state::{Page, State, WACKCODE_RANGES};
use crate::theme::{self, GUTTER, ProjectColors};
use crate::aurora::Palette;
use crate::widgets::columns::{self, Geometry, Scale};
use crate::widgets::marks::{self, Tints};

const CHART_H: f32 = 210.0;
const CHAT_ROW_H: f32 = 40.0;
const TIMELINE_H: f32 = 300.0;
const CHATS_H: f32 = 440.0;
const TIMELINE_FIRST: usize = 60;

fn cyan() -> Color { Color::srgb(0x00c2c2) }
fn green() -> Color { Color::srgb(0x7cf0b4) }
fn blue() -> Color { Color::srgb(0x6fb0ff) }
fn red() -> Color { Color::srgb(0xff6b81) }
fn amber() -> Color { Color::srgb(0xffb000) }

fn purpose_color(name: &str) -> Color {
    Color::srgb(match name {
        "code" => 0x00c2c2,
        "chat" => 0xffb000,
        "subagent" => 0x3d8eff,
        "compaction" => 0x7c5cff,
        "title" => 0xc8e600,
        "branch_summary" => 0xff1f6f,
        "goal_verification" => 0xff4d00,
        "commit_message" => 0x8a8578,
        "step_summary" => 0xc45fb0,
        _ => 0x6a6a6a,
    })
}

fn purpose_label(name: &str) -> String {
    match name {
        "code" => "code".into(),
        "chat" => "chat".into(),
        "subagent" => "sub-agents".into(),
        "compaction" => "compaction".into(),
        "title" => "titles".into(),
        "branch_summary" => "branch summaries".into(),
        "goal_verification" => "goal verification".into(),
        "commit_message" => "commit messages".into(),
        "step_summary" => "step summaries".into(),
        other => other.to_string(),
    }
}

fn mode_color(mode: &str) -> Color {
    match mode {
        "code" | "chat" => purpose_color(mode),
        _ => Color::srgb(0x8a8578),
    }
}

fn provider_color(name: &str) -> Color {
    match name.to_lowercase().as_str() {
        "openai" | "open ai" => Color::srgb(0x10a37f),
        "anthropic" => Color::srgb(0xd97757),
        "google" | "gemini" | "google ai" => Color::srgb(0x4796e3),
        "deepseek" => Color::srgb(0x4d6bfe),
        "kimi" | "moonshot" => Color::srgb(0x007cff),
        "z.ai" | "zai" => Color::srgb(0xaaa597),
        "openrouter" => Color::srgb(0x9a9ab0),
        "xai" | "x.ai" | "grok" => Color::srgb(0xffffff),
        _ => Color::srgb(0x7c7c86),
    }
}

fn project_colors(page: &WackCodePage) -> ProjectColors {
    ProjectColors::new(page.project_pins.iter().map(String::as_str))
}

fn tints(page: &WackCodePage) -> Tints<'_> {
    Tints::new(page.models.iter().map(|m| m.name.as_str()))
}

fn success_rate(chat: &WackCodeChat) -> f64 {
    if chat.calls <= 0 {
        0.0
    } else {
        chat.completed as f64 / chat.calls as f64 * 100.0
    }
}

/// The figures that count in, keyed by the thing shown rather than its rank.
pub fn figures(page: &WackCodePage) -> Vec<(String, f64)> {
    let calls = page.calls.max(1) as f64;
    let success = if page.calls > 0 { page.completed as f64 / calls * 100.0 } else { 0.0 };
    let sub = if page.total_tokens > 0 {
        page.subagent_tokens as f64 / page.total_tokens as f64 * 100.0
    } else {
        0.0
    };
    let mut out = vec![
        ("wackcode/tokens".into(), page.total_tokens as f64),
        ("wackcode/cost".into(), page.cost_usd.unwrap_or(0.0)),
        ("wackcode/chats".into(), page.chats as f64),
        ("wackcode/calls".into(), page.calls as f64),
        ("wackcode/success".into(), success),
        ("wackcode/sub".into(), sub),
    ];
    for p in &page.purposes {
        out.push((format!("wackcode/purpose/{}", p.name), p.tokens as f64));
    }
    for m in &page.models {
        out.push((format!("wackcode/model/{}", m.name), m.tokens as f64));
    }
    for m in &page.modes {
        out.push((format!("wackcode/mode/{}", m.name), m.tokens as f64));
    }
    for p in &page.providers {
        out.push((format!("wackcode/provider/{}", p.name), p.tokens as f64));
    }
    for p in &page.projects {
        out.push((format!("wackcode/project/{}", p.project), p.tokens as f64));
    }
    out
}

/// Behind the page is WackCode's cyan.
pub fn palette(s: &State) -> Option<Palette> {
    (s.page == Page::WackCode).then(|| Palette::one(cyan()))
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let Some(page) = s.wackcode.page.as_deref() else {
        if let Some(e) = &s.wackcode.error {
            return col()
                .key("wackcode")
                .w_full()
                .px(GUTTER)
                .pt(40.0)
                .child(text(format!("couldn't read WackCode usage: {e}")).font(theme::BODY).color(theme::dim()));
        }
        return waiting(s);
    };
    let mut body = col().key("wackcode").w_full().child(rise(head(s, page), 0));
    if let Some(e) = &s.wackcode.error {
        body = body.child(row().w_full().px(GUTTER).pt(8.0).child(
            text(format!("couldn't refresh WackCode usage: {e}")).font(theme::LABEL).color(theme::dim()),
        ));
    }
    if page.calls == 0 {
        let message = if page.has_history {
            "no WackCode calls in this range".to_string()
        } else {
            "no WackCode calls recorded yet · turn usage recording on in WackCode Settings → Integrations".to_string()
        };
        return body.child(text(message).font(theme::CAPTION).color(theme::dim()).px(GUTTER).pt(46.0));
    }
    body.child(rise(stats(s, page), 1))
        .child(rise(chart(s, page), 2))
        .child(rise(breakdowns(s, page), 3))
        .child(rise(chats(s, page), 4))
}

fn head(s: &State, page: &WackCodePage) -> El {
    let sub = format!(
        "{} chats · {} calls · {}",
        format::grouped(page.chats),
        format::grouped(page.calls),
        range_text(page.range)
    );
    let ranges = row().gap(18.0).children(WACKCODE_RANGES.map(|r| {
        nav_word(
            format!("wackcode/range/{}", r.label()),
            r.label(),
            s.wackcode.range == r,
            theme::NAV_SM,
            move |s: &mut State, _: &mut rune::Tx| s.set_wackcode_range(r),
        )
    }));
    row()
        .key("wackcode/head")
        .w_full()
        .px(GUTTER)
        .pt(10.0)
        .items_end()
        .justify_between()
        .gap(32.0)
        .child(
            col()
                .child(
                    row()
                        .items_center()
                        .gap(16.0)
                        .child(theme::glow(dot(14.0, cyan()), cyan(), 18.0))
                        .child(
                            text("wackcode")
                                .font(theme::TITLE)
                                .color(theme::bright())
                                .text_shadow(0.0, 0.0, 36.0, cyan().alpha(0.55)),
                        ),
                )
                .child(text(sub).font(theme::CAPTION).color(theme::soft()).mt(10.0)),
        )
        .child(ranges)
}

fn stat(_s: &State, key: &str, settled: String, shown: String, color: Color, caption: String) -> El {
    col()
        .key(format!("wackcode/stat/{key}"))
        .child(figure(format!("wackcode/stat/{key}/value"), shown, settled, theme::CARD_STAT, color))
        .child(text(caption).font(theme::LABEL).color(theme::dim()).mt(8.0))
}

fn sparkline(page: &WackCodePage) -> Option<El> {
    if page.days.len() < 2 {
        return None;
    }
    let mut h = DefaultHasher::new();
    page.days.len().hash(&mut h);
    for d in &page.days {
        d.tokens.hash(&mut h);
    }
    Some(rune::memo("wackcode/sparkline", h.finish(), || {
        let max = page.days.iter().map(|d| d.tokens).max().unwrap_or(0).max(1) as f32;
        let n = page.days.len();
        let pts: Vec<[f32; 2]> = page
            .days
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let x = i as f32 / (n - 1) as f32 * 220.0;
                let y = 42.0 - d.tokens as f32 / max * 40.0;
                [x, y]
            })
            .collect();
        let path = columns::smooth(&pts, 42.0);
        let line = canvas(Shape::new().stroke_path(&path, 1.6, LineCap::Round, cyan()).view_box(220.0, 44.0)).w(168.0).h(34.0);
        theme::glow(line, cyan(), 5.0).ml(18.0).mb(20.0)
    }))
}

fn stats(s: &State, page: &WackCodePage) -> El {
    let (num, _unit) = format::tokens_split(s.counted("wackcode/tokens", page.total_tokens as f64).round() as i64);
    let (settled_num, settled_unit) = format::tokens_split(page.total_tokens);
    let cost = if page.cost_usd.is_some() {
        format::cost(Some(s.counted("wackcode/cost", page.cost_usd.unwrap_or(0.0))))
    } else {
        "—".into()
    };
    let settled_cost = format::cost(page.cost_usd);
    let per_m = page
        .cost_usd
        .filter(|_| page.total_tokens > 0)
        .map(|c| format!(" · ${:.2} per million", c / page.total_tokens as f64 * 1_000_000.0))
        .unwrap_or_default();
    let chats = format::grouped(s.counted("wackcode/chats", page.chats as f64).round() as i64);
    let settled_chats = format::grouped(page.chats);
    let success = if page.calls > 0 {
        s.counted("wackcode/success", page.completed as f64 / page.calls as f64 * 100.0)
    } else {
        0.0
    };
    let settled_success = if page.calls > 0 { page.completed as f64 / page.calls as f64 * 100.0 } else { 0.0 };
    let sub = if page.total_tokens > 0 {
        s.counted("wackcode/sub", page.subagent_tokens as f64 / page.total_tokens as f64 * 100.0)
    } else {
        0.0
    };
    let settled_sub = if page.total_tokens > 0 {
        page.subagent_tokens as f64 / page.total_tokens as f64 * 100.0
    } else {
        0.0
    };

    let mut strip = row()
        .key("wackcode/stats")
        .w_full()
        .px(GUTTER)
        .pt(38.0)
        .items_end()
        .justify_between()
        .gap(16.0)
        .flex_wrap();
    let mut hero = row().key("wackcode/hero").items_end().gap(0.0).child(
        col()
            .child(
                row()
                    .items_end()
                    .child(figure("wackcode/hero/tokens", num, settled_num, theme::CARD_HERO, theme::bright()))
                    .child(text(settled_unit.to_string()).font(theme::CARD_UNIT).color(theme::dim()).ml(8.0).mb(8.0)),
            )
            .child(
                text(format!("wackcode tokens · {}", range_text(page.range)))
                    .font(theme::LABEL)
                    .color(theme::dim())
                    .mt(8.0),
            ),
    );
    if let Some(side) = sparkline(page) {
        hero = hero.child(side);
    }
    strip = strip.child(hero);
    strip = strip
        .child(stat(
            s,
            "cost",
            settled_cost,
            cost,
            theme::bright(),
            format!("est. cost{per_m}"),
        ))
        .child(stat(
            s,
            "chats",
            settled_chats,
            chats,
            theme::bright(),
            format!("chats · {} model calls", format::grouped(page.calls)),
        ))
        .child(stat(
            s,
            "success",
            format!("{settled_success:.1}%"),
            format!("{success:.1}%"),
            green(),
            format!("success · {} failed · {} cancelled", format::grouped(page.failed), format::grouped(page.cancelled)),
        ))
        .child(stat(
            s,
            "sub",
            format!("{settled_sub:.0}%"),
            format!("{sub:.0}%"),
            blue(),
            format!(
                "sub-agents · {} in {} child calls",
                format::tokens(page.subagent_tokens),
                format::grouped(page.subagent_calls)
            ),
        ));
    strip
}

fn set_hover(s: &mut State, k: Option<usize>) {
    if s.wackcode.hover != k {
        s.wackcode.hover = k;
    }
}

fn chart(s: &State, page: &WackCodePage) -> El {
    let columns = page.columns();
    let geo = Geometry::new(columns);
    if geo.cols.is_empty() {
        return col();
    }
    let dates: Vec<String> = page.days.iter().map(|d| d.date.clone()).collect();
    let max = page.days.iter().map(|d| d.tokens).max().unwrap_or(0);
    let scale = Scale::new(max as f64);
    let hover = s.wackcode.hover.filter(|&k| k < geo.cols.len());
    let focus = s.wackcode.focus.as_deref().filter(|f| page.purposes.iter().any(|p| p.name == *f));

    let mut plot = el().key("wackcode/chart/plot").w_full().h(CHART_H).child(columns::grid("wackcode/chart", &scale, CHART_H));
    if let Some(k) = hover {
        plot = plot.child(columns::band("wackcode/chart", &geo, CHART_H, k));
    }
    plot = plot
        .children(columns::quiet("wackcode/chart", &geo, CHART_H, &dates))
        .children(purpose_bars(page, &geo, &scale, focus));
    if let Some(k) = hover {
        let total = match geo.cols[k] {
            Column::Day(i) => page.days[i].tokens as f64,
            Column::Quiet { .. } => 0.0,
        };
        plot = plot
            .child(columns::lit("wackcode/chart", &geo, CHART_H, &scale, total, k))
            .child(chart_tip(page, &geo, &dates, k, focus));
    }
    plot = plot.child(columns::pointer("wackcode/chart", &geo, CHART_H, set_hover));

    let active = page.active_days;
    let header = row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(24.0)
        .flex_wrap()
        .child(
            row()
                .items_center()
                .gap(6.0)
                .child(text("daily tokens by purpose").font(theme::CAPTION).color(theme::soft()))
                .child(
                    text(format!("{} active {}", format::grouped(active), if active == 1 { "day" } else { "days" }))
                        .font(theme::MONO_SM)
                        .color(theme::dim()),
                ),
        )
        .child(
            row().gap(18.0).flex_wrap().children(page.purposes.iter().map(|p| {
                let dim = focus.is_some_and(|f| f != p.name);
                let color = purpose_color(&p.name);
                row()
                    .key(format!("wackcode/legend/{}", p.name))
                    .items_center()
                    .gap(7.0)
                    .cursor(Cursor::Pointer)
                    .role("button")
                    .label(purpose_label(&p.name))
                    .opacity(if dim { 0.4 } else { 1.0 })
                    .opacity_motion(motion::GLIDE)
                    .on_press({
                        let name = p.name.clone();
                        move |s: &mut State, _: &mut rune::Tx| {
                            if s.wackcode.focus.as_deref() == Some(name.as_str()) {
                                s.wackcode.focus = None;
                            } else {
                                s.wackcode.focus = Some(name.clone());
                            }
                        }
                    })
                    .child(theme::glow(dot(6.0, color), color, 6.0))
                    .child(text(purpose_label(&p.name)).font(theme::LABEL).color(theme::soft()))
            })),
        );

    col()
        .key("wackcode/chart")
        .w_full()
        .px(GUTTER)
        .pt(46.0)
        .child(header)
        .child(
            row()
                .key("wackcode/chart/plot-row")
                .w_full()
                .mt(20.0)
                .gap(12.0)
                .child(columns::ticks("wackcode/chart", &scale, CHART_H, theme::axis(), Align::End))
                .child(col().grow(1.0).min_w(0.0).child(plot).child(columns::x_axis("wackcode/chart", &geo, &dates))),
        )
}

fn purpose_bars(page: &WackCodePage, geo: &Geometry, scale: &Scale, focus: Option<&str>) -> Vec<El> {
    let mut base_hash = DefaultHasher::new();
    (scale.top.to_bits(), geo.cols.len(), page.purposes.len()).hash(&mut base_hash);
    for (k, column) in geo.cols.iter().enumerate() {
        if let Column::Day(i) = *column {
            let day = &page.days[i];
            (k, &day.date, geo.x[k].to_bits(), geo.w[k].to_bits()).hash(&mut base_hash);
            day.by_purpose.hash(&mut base_hash);
        }
    }
    let base_ver = base_hash.finish();

    let mut layers = Vec::new();
    let spread = (geo.cols.len() as f32 * 0.008).min(motion::GROW_SPREAD);
    for (pi, p) in page.purposes.iter().enumerate() {
        let any = geo.cols.iter().any(|c| matches!(*c, Column::Day(i) if page.days[i].by_purpose.get(pi).copied().unwrap_or(0) > 0));
        if !any {
            continue;
        }
        let color = purpose_color(&p.name);
        let mut lh = DefaultHasher::new();
        (base_ver, pi, &p.name).hash(&mut lh);
        let slots_el = rune::memo(format!("wackcode/layer/{}/slots", p.name), lh.finish(), || {
            let dense = geo.cols.len() > 48;
            let mut slots = Vec::new();
            for (k, column) in geo.cols.iter().enumerate() {
                let Column::Day(i) = *column else { continue };
                let day = &page.days[i];
                let tokens = day.by_purpose.get(pi).copied().unwrap_or(0);
                if tokens <= 0 {
                    continue;
                }
                let lower: i64 = day.by_purpose.iter().take(pi).sum();
                let above = day.by_purpose.iter().skip(pi + 1).any(|&v| v > 0);
                let raw_seg_h = tokens as f32 / scale.top as f32 * CHART_H;
                let seg_h = raw_seg_h.max(0.8);
                let lower_h = lower as f32 / scale.top as f32 * CHART_H;
                let cum_h = ((lower + tokens) as f32 / scale.top as f32 * CHART_H).max(1.0);
                let r = if above { 0.0 } else { 2.5 };
                let delay = spread * k as f32 / geo.cols.len().max(1) as f32;
                if dense {
                    let vis_h = if above { seg_h } else { (cum_h - lower_h).clamp(0.0, seg_h) };
                    let top = (CHART_H - lower_h - vis_h).max(0.0);
                    slots.push(
                        el().key(format!("wackcode/bar/{}/{}", p.name, day.date))
                            .absolute_frac(geo.x[k] + geo.w[k] * 0.14, 0.0)
                            .mt(top)
                            .w_frac(geo.w[k] * 0.72)
                            .min_w(1.0)
                            .h(vis_h)
                            .fill(color)
                            .corners([r, r, 0.0, 0.0])
                            .clip_corners([r, r, 0.0, 0.0])
                            .transition(Transition::move_edge(Edge::Bottom))
                            .transition_motion(motion::GROW, Anim::INSTANT)
                            .enter_delay(delay),
                    );
                } else {
                    let seg = el()
                        .w_full()
                        .h(seg_h)
                        .mb(lower_h)
                        .fill(color)
                        .corners([r, r, 0.0, 0.0])
                        .clip_corners([r, r, 0.0, 0.0]);
                    let grow = col()
                        .key(format!("wackcode/bar/{}/{}", p.name, day.date))
                        .w_frac(0.72)
                        .max_w(40.0)
                        .min_w(1.0)
                        .h(cum_h)
                        .justify_end()
                        .items_center()
                        .clip_y()
                        .transition(Transition::move_edge(Edge::Bottom))
                        .transition_motion(motion::GROW, Anim::INSTANT)
                        .enter_delay(delay)
                        .child(seg);
                    slots.push(
                        col()
                            .key(format!("wackcode/slot/{}/{}", p.name, day.date))
                            .absolute_frac(geo.x[k], 0.0)
                            .w_frac(geo.w[k])
                            .h(CHART_H)
                            .justify_end()
                            .items_center()
                            .child(grow),
                    );
                }
            }
            el().absolute(0.0, 0.0).w_full().h(CHART_H).clip_y().children(slots)
        });
        let dim = focus.is_some_and(|f| f != p.name);
        let layer = el()
            .key(format!("wackcode/layer/{}", p.name))
            .absolute(0.0, 0.0)
            .w_full()
            .h(CHART_H)
            .child(slots_el);
        layers.push(
            theme::glow(layer, color.alpha(if dim { 0.12 } else { 0.45 }), 7.0)
                .opacity(if dim { 0.14 } else { 1.0 })
                .opacity_motion(motion::GLIDE),
        );
    }
    layers
}

fn chart_tip(page: &WackCodePage, geo: &Geometry, dates: &[String], k: usize, focus: Option<&str>) -> El {
    const W: f32 = 216.0;
    let tip = columns::tip("wackcode/chart", W);
    let tip = match geo.cols[k] {
        Column::Quiet { first, days } => {
            let (from, to) = (&dates[first], &dates[first + days - 1]);
            tip.child(text(format!("{} – {}", format::short_date(from), format::short_date(to))).font(theme::LABEL).color(theme::dim()))
                .child(text(format!("{days} quiet days")).font(theme::SMALL_STAT).color(theme::bright()).mt(6.0).mb(10.0))
                .child(text("no usage").font(theme::LABEL).color(theme::soft()))
        }
        Column::Day(i) => {
            let day = &page.days[i];
            let mut order: Vec<(usize, i64)> = day
                .by_purpose
                .iter()
                .copied()
                .enumerate()
                .filter(|(_, v)| *v > 0)
                .collect();
            order.sort_by_key(|x| std::cmp::Reverse(x.1));
            let mut rows = col().gap(7.0);
            for (j, v) in order {
                let p = &page.purposes[j];
                let color = purpose_color(&p.name);
                let dim = focus.is_some_and(|f| f != p.name);
                rows = rows.child(
                    row()
                        .key(format!("wackcode/tip/{}", p.name))
                        .items_center()
                        .gap(10.0)
                        .opacity(if dim { 0.35 } else { 1.0 })
                        .opacity_motion(motion::GLIDE)
                        .child(theme::glow(dot(6.0, color), color, 6.0))
                        .child(text(purpose_label(&p.name)).font(theme::LABEL).color(theme::soft()).grow(1.0))
                        .child(text(format::tokens(v)).font(theme::MONO_SM).color(theme::text())),
                );
            }
            tip.child(text(format::day_label(&day.date)).font(theme::LABEL).color(theme::dim()))
                .child(text(format!("{} tokens", format::tokens(day.tokens))).font(theme::TIP_NUM).color(theme::bright()).mt(6.0).mb(12.0))
                .child(rows)
        }
    };
    columns::place(tip, geo, k, W)
}

fn subhead(title: &str, count: Option<String>) -> El {
    let mut out = row().key(format!("wackcode/subhead/{title}")).items_center().gap(6.0);
    out = out.child(text(title.to_string()).font(theme::CAPTION).color(theme::soft()));
    if let Some(count) = count {
        out = out.child(text(count).font(theme::MONO_SM).color(theme::dim()));
    }
    out
}

fn breakdowns(s: &State, page: &WackCodePage) -> El {
    row()
        .key("wackcode/breakdowns")
        .w_full()
        .px(GUTTER)
        .pt(48.0)
        .gap(56.0)
        .flex_wrap()
        .child(work_mix(s, page))
        .child(models(s, page))
        .child(
            col()
                .key("wackcode/side")
                .grow(1.0)
                .min_w(250.0)
                .gap(30.0)
                .child(modes(s, page))
                .child(providers(s, page))
                .child(projects(s, page)),
        )
}

fn share_tracks() -> [GridTrack; 5] {
    [
        GridTrack::new(22.0, 0.0),
        GridTrack::new(126.0, 2.0),
        GridTrack::new(58.0, 0.8),
        GridTrack::new(58.0, 0.0),
        GridTrack::new(96.0, 0.0),
    ]
}

fn calls_label(n: i64) -> String {
    format!("{} {}", format::grouped(n), if n == 1 { "call" } else { "calls" })
}

fn mix_row(s: &State, rank: usize, p: &WackCodeShare, max: i64, focus: Option<&str>) -> El {
    let color = purpose_color(&p.name);
    let dim = focus.is_some_and(|f| f != p.name);
    let frac = if max > 0 { (p.tokens as f32 / max as f32).clamp(0.015, 1.0) } else { 0.015 };
    let tokens = s.counted(&format!("wackcode/purpose/{}", p.name), p.tokens as f64).round() as i64;
    row()
        .key(format!("wackcode/mix/{}", p.name))
        .w_full()
        .grid_columns(&share_tracks())
        .items_center()
        .h(31.0)
        .opacity(if dim { 0.3 } else { 1.0 })
        .opacity_motion(motion::GLIDE)
        .child(
            col()
                .size(22.0, 22.0)
                .radius(7.0)
                .fill(color)
                .drop_shadow(0.0, 0.0, 12.0, color.alpha(0.45))
                .center()
                .child(text(rank.to_string()).font(theme::RANK).color(theme::ink_on(color))),
        )
        .child(row().px(8.0).min_w(0.0).child(text(purpose_label(&p.name)).font(theme::LABEL).color(theme::text()).truncate()))
        .child(
            row()
                .px(8.0)
                .h(6.0)
                .radius(3.0)
                .fill(Color::WHITE.alpha(0.04))
                .child(el().h_full().radius(3.0).w_frac(frac).fill(color).drop_shadow(0.0, 0.0, 10.0, color.alpha(0.55))),
        )
        .child(
            row().px(8.0).w_full().justify_end().child(
                text(format::tokens(tokens)).font(theme::MONO_SM).color(theme::bright()),
            ),
        )
        .child(
            row().px(8.0).w_full().justify_end().child(
                text(calls_label(p.calls)).font(theme::MONO_XS).color(theme::dim()),
            ),
        )
}

fn work_mix(s: &State, page: &WackCodePage) -> El {
    let mut rows: Vec<&WackCodeShare> = page.purposes.iter().collect();
    rows.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.name.cmp(&b.name)));
    let max = rows.first().map_or(0, |p| p.tokens);
    let focus = s.wackcode.focus.as_deref();
    col()
        .key("wackcode/mix")
        .grow(1.4)
        .min_w(360.0)
        .child(subhead("work mix", Some(format!("{} purposes", page.purposes.len()))))
        .children(rows.into_iter().enumerate().map(|(i, p)| {
            let mut r = mix_row(s, i + 1, p, max, focus);
            if i == 0 {
                r = r.mt(12.0);
            }
            r
        }))
}

fn model_row(s: &State, rank: usize, m: &WackCodeShare, max: i64, page: &WackCodePage, range: tt_core::pages::overview::Range) -> El {
    let tints = tints(page);
    let (family, frank) = tints.of(&m.name);
    let color = tints.color(&m.name);
    let frac = if max > 0 { (m.tokens as f32 / max as f32).clamp(0.015, 1.0) } else { 0.015 };
    let tokens = s.counted(&format!("wackcode/model/{}", m.name), m.tokens as f64).round() as i64;
    let name = m.name.clone();
    row()
        .key(format!("wackcode/model-row/{}", m.name))
        .w_full()
        .grid_columns(&share_tracks())
        .items_center()
        .h(31.0)
        .cursor(Cursor::Pointer)
        .role("button")
        .label(m.name.clone())
        .on_press(move |s: &mut State| s.open_card_at(name.clone(), range))
        .child(marks::rank_tile(rank, family, frank))
        .child(
            row()
                .px(8.0)
                .min_w(0.0)
                .child(text(m.name.clone()).font(theme::LABEL).color(tints.text(&m.name)).truncate()),
        )
        .child(
            row()
                .px(8.0)
                .h(6.0)
                .radius(3.0)
                .fill(Color::WHITE.alpha(0.04))
                .child(
                    marks::family_fill(el(), family, frank)
                        .h_full()
                        .radius(3.0)
                        .w_frac(frac)
                        .drop_shadow(0.0, 0.0, 10.0, color.alpha(0.55)),
                ),
        )
        .child(
            row().px(8.0).w_full().justify_end().child(
                text(format::tokens(tokens)).font(theme::MONO_SM).color(theme::bright()),
            ),
        )
        .child(
            row().px(8.0).w_full().justify_end().child(
                text(calls_label(m.calls)).font(theme::MONO_XS).color(theme::dim()),
            ),
        )
}

fn models(s: &State, page: &WackCodePage) -> El {
    let max = page.models.first().map_or(0, |m| m.tokens);
    let range = page.range;
    col()
        .key("wackcode/models")
        .grow(1.4)
        .min_w(360.0)
        .child(subhead("models", Some(format!("{} used", page.models.len()))))
        .children(page.models.iter().take(6).enumerate().map(|(i, m)| {
            let mut r = model_row(s, i + 1, m, max, page, range);
            if i == 0 {
                r = r.mt(12.0);
            }
            r
        }))
}

fn mode_tokens(s: &State, m: &WackCodeShare) -> i64 {
    s.counted(&format!("wackcode/mode/{}", m.name), m.tokens as f64).round() as i64
}

fn provider_tokens(s: &State, p: &WackCodeShare) -> i64 {
    s.counted(&format!("wackcode/provider/{}", p.name), p.tokens as f64).round() as i64
}

fn project_tokens(s: &State, p: &WackCodeProject) -> i64 {
    s.counted(&format!("wackcode/project/{}", p.project), p.tokens as f64).round() as i64
}

fn mini_row(name: String, color: Color, tokens: String, share: String) -> El {
    row()
        .w_full()
        .h(26.0)
        .gap(10.0)
        .items_center()
        .child(theme::glow(dot(7.0, color), color, 6.0))
        .child(text(name).font(theme::LABEL).color(theme::text()).grow(1.0).min_w(0.0).truncate())
        .child(text(tokens).font(theme::MONO_SM).color(theme::bright()).w(58.0).align(Align::End))
        .child(text(share).font(theme::MONO_XS).color(theme::dim()).w(40.0).align(Align::End))
}

fn modes(s: &State, page: &WackCodePage) -> El {
    let total = page.total_tokens.max(1) as f32;
    let bar = row()
        .key("wackcode/modes/bar")
        .w_full()
        .h(6.0)
        .gap(3.0)
        .mb(12.0)
        .children(page.modes.iter().map(|m| {
            let color = mode_color(&m.name);
            el()
                .h(6.0)
                .radius(3.0)
                .w_frac((m.tokens as f32 / total - 0.004).max(0.004))
                .fill(color)
                .drop_shadow(0.0, 0.0, 12.0, color.alpha(0.55))
        }));
    col()
        .key("wackcode/modes")
        .w_full()
        .child(subhead("modes", None).mb(14.0))
        .child(bar)
        .children(page.modes.iter().map(|m| {
            mini_row(
                m.name.clone(),
                mode_color(&m.name),
                format::tokens(mode_tokens(s, m)),
                format::share(m.tokens as f64 / page.total_tokens.max(1) as f64),
            )
        }))
}

fn providers(s: &State, page: &WackCodePage) -> El {
    col()
        .key("wackcode/providers")
        .w_full()
        .gap(0.0)
        .child(subhead("providers", None).mb(8.0))
        .children(page.providers.iter().take(4).map(|p| {
            mini_row(
                p.name.clone(),
                provider_color(&p.name),
                format::tokens(provider_tokens(s, p)),
                format::share(p.tokens as f64 / page.total_tokens.max(1) as f64),
            )
        }))
}

fn project_row(s: &State, p: &WackCodeProject, page: &WackCodePage) -> El {
    let colors = project_colors(page);
    let color = colors.color(&p.project, p.paint.pin.as_deref(), p.paint.slot);
    let name = p.label.clone();
    let project = p.project.clone();
    let range = page.range;
    let row_el = mini_row(
        name,
        color,
        format::tokens(project_tokens(s, p)),
        format::share(p.tokens as f64 / page.total_tokens.max(1) as f64),
    )
    .key(format!("wackcode/project/{}", p.project));
    if p.project == "unknown" {
        row_el
    } else {
        row_el
            .cursor(Cursor::Pointer)
            .role("button")
            .label(p.project.clone())
            .on_press(move |s: &mut State| s.open_project_at(project.clone(), range))
    }
}

fn projects(s: &State, page: &WackCodePage) -> El {
    col()
        .key("wackcode/projects")
        .w_full()
        .child(subhead("projects", None).mb(8.0))
        .children(page.projects.iter().take(4).map(|p| project_row(s, p, page)))
}

fn chat_tracks() -> [GridTrack; 10] {
    [
        (150.0, 2.4),
        (96.0, 1.2),
        (120.0, 1.7),
        (44.0, 0.5),
        (62.0, 0.6),
        (70.0, 0.7),
        (74.0, 0.7),
        (60.0, 0.5),
        (86.0, 0.7),
        (58.0, 0.5),
    ]
    .map(|(min, share)| GridTrack::new(min, share))
}

fn short_id(id: &str) -> String {
    id.strip_prefix("chat-").unwrap_or(id).chars().take(8).collect()
}

fn span_text(ms: i64) -> String {
    let mins = ms.max(0) / 60_000;
    if mins == 0 {
        "<1m".into()
    } else if mins < 60 {
        format!("{mins}m")
    } else {
        format!("{}h {:02}m", mins / 60, mins % 60)
    }
}

fn duration_text(ms: i64) -> String {
    if ms <= 0 {
        return "—".into();
    }
    if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{}m {:02}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

fn clock_seconds(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| t.to_zoned(jiff::tz::TimeZone::system()).strftime("%H:%M:%S").to_string())
        .unwrap_or_else(|_| "--:--:--".into())
}

fn table_cell(t: El, align: Align) -> El {
    row().px(8.0).min_w(0.0).justify_end_if(align == Align::End).child(t)
}

trait JustifyEndIf {
    fn justify_end_if(self, yes: bool) -> Self;
}

impl JustifyEndIf for El {
    fn justify_end_if(self, yes: bool) -> Self {
        if yes { self.justify_end() } else { self }
    }
}

fn chat_header() -> El {
    let heading = |label: &str, align: Align| {
        text(label.to_string())
            .font(theme::LABEL)
            .color(theme::axis())
            .align(align)
            .w_full()
            .px(8.0)
    };
    row()
        .key("wackcode/chats/head")
        .w_full()
        .grid_columns(&chat_tracks())
        .items_center()
        .pb(10.0)
        .child(heading("chat", Align::Start))
        .child(heading("project", Align::Start))
        .child(heading("models", Align::Start))
        .child(heading("calls", Align::End))
        .child(heading("sub-agents", Align::End))
        .child(heading("tokens", Align::End))
        .child(heading("est. cost", Align::End))
        .child(heading("success", Align::End))
        .child(heading("started", Align::End))
        .child(heading("span", Align::End))
}

fn chat_row(s: &State, page: &WackCodePage, c: &WackCodeChat, now: i64) -> El {
    let open = s.wackcode.is_open(&c.session_id);
    let colors = project_colors(page);
    let project_color = colors.color(&c.project, c.project_paint.pin.as_deref(), c.project_paint.slot);
    let copied = s.wackcode.copied.as_deref() == Some(c.session_id.as_str());
    let session = c.session_id.clone();
    let copy_id = c.session_id.clone();
    let mode_color = mode_color(&c.mode);
    let models = if c.models.is_empty() {
        "—".to_string()
    } else if c.models.len() > 3 {
        format!("{} +{}", c.models.iter().take(3).cloned().collect::<Vec<_>>().join(" · "), c.models.len() - 3)
    } else {
        c.models.join(" · ")
    };
    let success = success_rate(c);
    let (success_color, success_text) = if c.failed > 0 {
        (Color::srgb(0xff8fa0), format!("{success:.0}%"))
    } else if c.cancelled > 0 {
        (Color::srgb(0xffc94d), format!("{success:.0}%"))
    } else {
        (theme::soft(), format!("{success:.0}%"))
    };
    let started = format!("{} {}", format::day_ago(c.first_ts, now), format::clock(c.first_ts));

    row()
        .key(format!("wackcode/chat/{}", c.session_id))
        .w_full()
        .h(CHAT_ROW_H)
        .grid_columns(&chat_tracks())
        .items_center()
        .radius(12.0)
        .fill(if open { cyan().alpha(0.07) } else { Color::TRANSPARENT })
        .hover_fill(Color::WHITE.alpha(0.04))
        .hover_group()
        .cursor(Cursor::Pointer)
        .role("button")
        .label(format!("chat {}", short_id(&c.session_id)))
        .on_press(move |s: &mut State| s.wackcode.toggle_chat(&session))
        .child(
            row()
                .px(8.0)
                .items_center()
                .gap(6.0)
                .min_w(0.0)
                .child(
                    text("›")
                        .font(theme::MONO_SM)
                        .color(if open { cyan() } else { theme::dim() })
                        .rotate(if open { std::f32::consts::FRAC_PI_2 } else { 0.0 })
                        .w(10.0),
                )
                .child(theme::glow(dot(6.0, mode_color), mode_color, 6.0))
                .child(text(c.mode.clone()).font(theme::LABEL).color(mode_color))
                .child(text(short_id(&c.session_id)).font(theme::MONO_SM).color(theme::soft()).truncate())
                .child(
                    text(if copied { "copied" } else { "copy" })
                        .key(format!("wackcode/chat/{}/copy", c.session_id))
                        .font(theme::MONO_XXS)
                        .color(theme::axis())
                        .group_color(theme::text())
                        .group_opacity(if copied { 1.0 } else { 0.0 }, 1.0)
                        .cursor(Cursor::Pointer)
                        .role("button")
                        .label("copy chat id")
                        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                            tx.copy(copy_id.clone());
                            s.wackcode.copied = Some(copy_id.clone());
                        }),
                ),
        )
        .child(
            row()
                .px(8.0)
                .items_center()
                .gap(8.0)
                .min_w(0.0)
                .child(dot(6.0, project_color))
                .child(text(c.project_label.clone()).font(theme::LABEL).color(theme::soft()).truncate()),
        )
        .child(
            row()
                .px(8.0)
                .min_w(0.0)
                .child(text(models).font(theme::LABEL).color(theme::soft()).truncate()),
        )
        .child(table_cell(text(format::grouped(c.calls)).font(theme::MONO_SM).color(theme::soft()), Align::End))
        .child(table_cell(
            text(if c.subagents > 0 { format::grouped(c.subagents) } else { "—".into() }).font(theme::MONO_SM).color(theme::dim()),
            Align::End,
        ))
        .child(table_cell(text(format::tokens(c.tokens)).font(theme::MONO_CELL).color(theme::bright()), Align::End))
        .child(table_cell(text(format::cost(c.cost_usd)).font(theme::MONO_SM).color(theme::soft()), Align::End))
        .child(table_cell(text(success_text).font(theme::MONO_SM).color(success_color), Align::End))
        .child(table_cell(text(started).font(theme::MONO_XS).color(theme::dim()), Align::End))
        .child(table_cell(text(span_text(c.last_ts - c.first_ts)).font(theme::MONO_XS).color(theme::dim()), Align::End))
}

fn timeline_tracks() -> [GridTrack; 8] {
    [
        (16.0, 0.0),
        (70.0, 0.0),
        (122.0, 0.0),
        (96.0, 0.0),
        (120.0, 1.0),
        (62.0, 0.0),
        (58.0, 0.0),
        (74.0, 0.0),
    ]
    .map(|(min, share)| GridTrack::new(min, share))
}

fn call_row(i: usize, c: &WackCodeCall) -> El {
    let color = purpose_color(&c.purpose);
    let who = c.subagent_id.as_deref().map(|id| format!("└ {}", short_id(id))).unwrap_or_default();
    let (outcome, outcome_color) = match c.outcome.as_str() {
        "completed" => (String::new(), theme::dim()),
        "failed" => ("failed".into(), red()),
        "cancelled" => ("cancelled".into(), amber()),
        other => (other.to_string(), amber()),
    };
    row()
        .key(format!("wackcode/call/{i}"))
        .w_full()
        .h(26.0)
        .grid_columns(&timeline_tracks())
        .items_center()
        .child(col().items_start().child(theme::glow(dot(7.0, color), color, 8.0)))
        .child(text(clock_seconds(c.ts)).font(theme::MONO_XS).color(theme::dim()))
        .child(text(purpose_label(&c.purpose)).font(theme::LABEL).color(color).truncate())
        .child(text(who).font(theme::MONO_XS).color(blue()).truncate())
        .child(text(c.model.clone()).font(theme::LABEL).color(theme::soft()).truncate())
        .child(text(format::tokens(c.tokens)).font(theme::MONO_SM).color(theme::bright()).align(Align::End))
        .child(text(duration_text(c.duration_ms)).font(theme::MONO_XS).color(theme::dim()).align(Align::End))
        .child(text(outcome).font(theme::MONO_XS).color(outcome_color).align(Align::End))
}

fn timeline(s: &State, c: &WackCodeChat) -> El {
    let session = c.session_id.clone();
    let result = s.wackcode.calls.get(&session);
    let Some(result) = result else {
        return row()
            .key(format!("wackcode/timeline/{}", session))
            .w_full()
            .pl(54.0)
            .py(12.0)
            .child(text("loading calls…").font(theme::LABEL).color(theme::dim()));
    };
    let calls = match result {
        Ok(calls) => calls,
        Err(e) => {
            let retry_id = session.clone();
            return row()
                .key(format!("wackcode/timeline/{}", session))
                .w_full()
                .pl(54.0)
                .py(12.0)
                .gap(12.0)
                .items_center()
                .child(text(format!("couldn't read this chat's calls: {e}")).font(theme::LABEL).color(theme::dim()))
                .child(
                    text("try again")
                        .key(format!("wackcode/retry/{}", retry_id))
                        .font(theme::LABEL)
                        .color(theme::soft())
                        .cursor(Cursor::Pointer)
                        .role("button")
                        .label("try again")
                        .on_press(move |s: &mut State| s.wackcode.retry_calls(&retry_id)),
                );
        }
    };
    if calls.is_empty() {
        return row()
            .key(format!("wackcode/timeline/{}", session))
            .w_full()
            .pl(54.0)
            .py(12.0)
            .child(text("no visible calls in this chat").font(theme::LABEL).color(theme::dim()));
    }
    let revealed = s.wackcode.revealed.contains(&session);
    let shown = if revealed { calls.len() } else { calls.len().min(TIMELINE_FIRST) };
    let mut list = col().key(format!("wackcode/calls/{}", session)).w_full().py(6.0);
    for (i, call) in calls.iter().take(shown).enumerate() {
        list = list.child(call_row(i, call));
    }
    if calls.len() > shown {
        let reveal_id = session.clone();
        list = list.child(
            row()
                .key(format!("wackcode/more/{}", session))
                .h(26.0)
                .items_center()
                .cursor(Cursor::Pointer)
                .role("button")
                .label("show all calls")
                .on_press(move |s: &mut State| {
                    s.wackcode.revealed.insert(reveal_id.clone());
                })
                .child(
                    text(format!("+{} more calls", calls.len() - shown))
                        .font(theme::LABEL)
                        .color(theme::soft())
                        .hover_brightness(1.4),
                ),
        );
    }
    let line = el()
        .w(1.0)
        .h(TIMELINE_H - 24.0)
        .mr(18.0)
        .linear_gradient(
            PI,
            [
                (0.0, Color::TRANSPARENT),
                (0.06, cyan().alpha(0.6)),
                (0.94, cyan().alpha(0.6)),
                (1.0, Color::TRANSPARENT),
            ],
        )
        .drop_shadow(0.0, 0.0, 8.0, cyan().alpha(0.6));
    row()
        .key(format!("wackcode/timeline/{}", session))
        .w_full()
        .pl(28.0)
        .pr(10.0)
        .pb(14.0)
        .items_start()
        .child(line)
        .child(
            col()
                .key(format!("wackcode/timeline-scroll/{}", session))
                .grow(1.0)
                .min_w(0.0)
                .h(TIMELINE_H)
                .scroll(ScrollSpec::default())
                .mask_linear(PI, [(0.0, 1.0), (0.88, 1.0), (1.0, 0.0)])
                .child(list),
        )
}

fn chat_item(s: &State, i: usize) -> El {
    let Some(page) = s.wackcode.page.as_deref() else { return el() };
    let Some(c) = page.chat_rows.get(i) else { return el() };
    let now = jiff::Timestamp::now().as_millisecond();
    let mut item = col()
        .key(format!("wackcode/chat-item/{}", c.session_id))
        .w_full()
        .child(chat_row(s, page, c, now));
    if s.wackcode.is_open(&c.session_id) {
        item = item.child(timeline(s, c));
    }
    item
}

fn chats(s: &State, page: &WackCodePage) -> El {
    let mut h = DefaultHasher::new();
    (std::sync::Arc::as_ptr(s.wackcode.page.as_ref().unwrap()) as usize).hash(&mut h);
    page.chat_rows.len().hash(&mut h);
    let mut open: Vec<&String> = s.wackcode.open.iter().collect();
    open.sort();
    open.hash(&mut h);
    let mut revealed: Vec<&String> = s.wackcode.revealed.iter().collect();
    revealed.sort();
    revealed.hash(&mut h);
    s.wackcode.copied.hash(&mut h);
    s.wackcode.calls.len().hash(&mut h);
    let version = h.finish();

    let rows = col()
        .key("wackcode/chats/rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            page.chat_rows.len(),
            CHAT_ROW_H,
            |s: &State, i| match s.wackcode.page.as_ref().and_then(|p| p.chat_rows.get(i)) {
                Some(c) => Cow::Owned(format!("chat/{}", c.session_id)),
                None => Cow::Owned(format!("chat/{i}")),
            },
            chat_item,
        )
        .virtual_rows_version(version);
    let list = col()
        .key("wackcode/chats/scroll")
        .w_full()
        .h(CHATS_H)
        .scroll(ScrollSpec::default())
        .mask_linear(PI, [(0.0, 1.0), (0.88, 1.0), (1.0, 0.0)])
        .child(rows);
    col()
        .key("wackcode/chats")
        .w_full()
        .px(GUTTER)
        .pt(48.0)
        .pb(56.0)
        .child(
            row()
                .w_full()
                .items_baseline()
                .justify_between()
                .gap(24.0)
                .mb(14.0)
                .child(subhead("chats", Some(format::grouped(page.chats))))
                .child(text("open a chat for its call timeline").font(theme::LABEL).color(theme::dim())),
        )
        .child(chat_header())
        .child(list)
}
