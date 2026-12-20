//! Activity: the all-time habit stats, the five biggest model-days for each
//! window, and the personal records. Days are UTC; the night habits are local.

use std::f32::consts::PI;

use rune::{Align, Anim, Color, Cursor, Cx, El, Edge, Transition, col, el, row, text};
use tt_core::pages::activity::{ActivityPage, PEAK_WINDOWS, PeakDay};
use tt_core::pages::overview::Range;

use crate::format;
use crate::motion;
use crate::pages::overview::waiting;
use crate::shell::{figure, nav_word, rise};
use crate::state::{Page, State};
use crate::theme::{self, GUTTER};
use crate::aurora::Palette;
use crate::widgets::columns;
use crate::widgets::glyphs::{self, ActivityIcon};
use crate::widgets::marks::{self, Tints};

const PEAK_H: f32 = 350.0;
const PEAK_BAR_MAX: f32 = 250.0;
const PEAK_BAR_MIN: f32 = 8.0;
const PEAK_BAR_W: f32 = 150.0;
const PEAK_COL_GAP: f32 = 32.0;
const PEAK_TIP_W: f32 = 232.0;

/// The figures that count in, by key (as the view reads them).
pub fn figures(page: &ActivityPage, window: Range) -> Vec<(String, f64)> {
    let mut out = vec![
        ("activity/current".to_string(), page.current_streak as f64),
        ("activity/best".to_string(), page.longest_streak as f64),
        ("activity/active".to_string(), page.active_days as f64),
    ];
    if let Some(share) = page.night_share {
        out.push(("activity/night".to_string(), share));
    }
    for (i, peak) in page.peaks_for(window).iter().enumerate() {
        out.push((format!("activity/peak/{i}"), peak.tokens as f64));
    }
    let r = &page.records;
    if let Some(x) = &r.biggest_day {
        out.push(("activity/record/day".to_string(), x.tokens as f64));
    }
    if let Some(x) = &r.biggest_week {
        out.push(("activity/record/week".to_string(), x.tokens as f64));
    }
    if let Some(x) = &r.biggest_month {
        out.push(("activity/record/month".to_string(), x.tokens as f64));
    }
    if let Some(x) = &r.most_calls {
        out.push(("activity/record/calls".to_string(), x.value as f64));
    }
    if let Some(x) = &r.most_models {
        out.push(("activity/record/models".to_string(), x.value as f64));
    }
    if let Some(x) = &r.most_harnesses {
        out.push(("activity/record/harnesses".to_string(), x.value as f64));
    }
    if let Some(x) = &r.longest_sitting {
        out.push(("activity/record/session".to_string(), x.seconds as f64));
    }
    out
}

fn tints(page: &ActivityPage) -> Tints<'_> {
    Tints::new(page.model_order.iter().map(String::as_str))
}

/// The colours behind the page: the selected window's top peaks.
pub fn palette(s: &State) -> Option<Palette> {
    if s.page != Page::Activity {
        return None;
    }
    let page = s.activity.page.as_deref()?;
    let tints = tints(page);
    Palette::families(page.peaks_for(s.activity.window).iter().map(|p| tints.of(&p.model)))
}

fn range_label(r: Range) -> &'static str {
    match r {
        Range::Y1 => "1 year",
        r => r.label(),
    }
}

fn plural(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn duration(seconds: i64) -> String {
    if seconds < 60 {
        return "<1m".into();
    }
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {minutes:02}m")
    } else {
        format!("{minutes}m")
    }
}

fn clock(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

fn show_tokens(v: f64) -> String {
    format::tokens(v.round() as i64)
}

fn show_count(v: f64) -> String {
    format::grouped(v.round() as i64)
}

fn show_duration(v: f64) -> String {
    duration(v.round() as i64)
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let Some(page) = s.activity.page.as_deref() else {
        return waiting(s);
    };
    let tints = tints(page);
    let page_el = col().key("activity").w_full().child(rise(head(page), 0));
    if page.first.is_none() {
        return page_el.child(text("no usage recorded yet").font(theme::BODY).color(theme::dim()).px(GUTTER).pt(46.0));
    }
    page_el
        .child(rise(stats(s, page), 1))
        .child(rise(peaks(s, page, &tints), 2))
        .child(rise(records(s, page), 3))
}

fn head(page: &ActivityPage) -> El {
    let sub = match page.first.as_deref() {
        Some(first) => format!("your habits across every harness · since {}", format::long_date(first)),
        None => "your habits across every harness".into(),
    };
    row()
        .key("activity/head")
        .w_full()
        .px(GUTTER)
        .pt(40.0)
        .items_end()
        .justify_between()
        .gap(40.0)
        .child(
            col()
                .child(text("activity").font(theme::TITLE).color(theme::bright()).text_shadow(0.0, 0.0, 40.0, Color::WHITE.alpha(0.14)))
                .child(text(sub).font(theme::CAPTION).color(theme::soft()).mt(10.0)),
        )
}

fn stats(s: &State, page: &ActivityPage) -> El {
    let current = page.current_streak as f64;
    let current_shown = s.counted("activity/current", current).round().to_string();
    let current_settled = page.current_streak.to_string();
    let current_caption = match (&page.current_since, page.current_streak) {
        (Some(since), n) if n > 0 => format!("current streak · since {}", format::short_date(since)),
        _ => "current streak · not today yet".into(),
    };
    let current_stat = col()
        .key("activity/stat/current")
        .child(
            row()
                .items_end()
                .child(figure("activity/current/value", current_shown, current_settled, theme::ACT_LEAD, theme::bright()))
                .child(text("days").font(theme::ACT_LEAD_UNIT).color(theme::dim()).ml(6.0).mb(5.0)),
        )
        .child(text(current_caption).font(theme::LABEL).color(theme::dim()).mt(10.0));

    let best = page.longest_streak as f64;
    let best_shown = s.counted("activity/best", best).round().to_string();
    let best_settled = page.longest_streak.to_string();
    let best_caption = if page.longest_current {
        "longest streak · still going".to_string()
    } else {
        match (page.longest_start.as_deref(), page.longest_end.as_deref()) {
            (Some(a), Some(b)) if a == b => format!("longest streak · {}", format::long_date(a)),
            (Some(a), Some(b)) => format!("longest streak · {} – {}", format::short_date(a), format::long_date(b)),
            _ => "longest streak".into(),
        }
    };
    let best_stat = col()
        .key("activity/stat/best")
        .child(
            row()
                .items_end()
                .child(figure("activity/best/value", best_shown, best_settled, theme::CARD_STAT, theme::bright()))
                .child(text("days").font(theme::CARD_STAT).color(theme::bright()).ml(6.0)),
        )
        .child(text(best_caption).font(theme::LABEL).color(theme::dim()).mt(9.0));

    let active = page.active_days as f64;
    let active_shown = s.counted("activity/active", active).round().to_string();
    let active_settled = page.active_days.to_string();
    let active_caption = page
        .first
        .as_deref()
        .map(|first| format!("active days · since {}", format::month_year(first)))
        .unwrap_or_else(|| "active days".into());
    let active_stat = col()
        .key("activity/stat/active")
        .child(
            row()
                .items_end()
                .child(figure("activity/active/value", active_shown, active_settled, theme::CARD_STAT, theme::bright()))
                .child(
                    text(format!("of {}", page.span_days))
                        .font(theme::BODY)
                        .color(theme::axis())
                        .ml(6.0)
                        .mb(3.0),
                ),
        )
        .child(text(active_caption).font(theme::LABEL).color(theme::dim()).mt(9.0));

    let night_value = match page.night_share {
        Some(share) => figure(
            "activity/night/value",
            format::percent(s.counted("activity/night", share)),
            format::percent(share),
            theme::CARD_STAT,
            theme::bright(),
        ),
        None => text("—").font(theme::CARD_STAT).color(theme::mute()),
    };
    let night = row()
        .key("activity/stat/night")
        .items_center()
        .gap(12.0)
        .child(glyphs::activity(ActivityIcon::Moon, Color::srgb(0x3d8eff), 30.0))
        .child(
            col()
                .child(night_value)
                .child(text("night owl · tokens 22:00–06:00").font(theme::LABEL).color(theme::dim()).mt(9.0)),
        );

    row()
        .key("activity/stats")
        .w_full()
        .px(GUTTER)
        .pt(36.0)
        .items_end()
        .justify_between()
        .gap(40.0)
        .flex_wrap()
        .child(current_stat)
        .child(best_stat)
        .child(active_stat)
        .child(night)
}

fn peaks(s: &State, page: &ActivityPage, tints: &Tints) -> El {
    let ui = &s.activity;
    let window = ui.window;
    let peaks = page.peaks_for(window);
    let ranges = row().gap(10.0).children(PEAK_WINDOWS.map(|r| {
        nav_word(
            format!("activity/range/{}", r.label()),
            range_label(r),
            ui.window == r,
            theme::NAV_SM,
            move |s: &mut State, _: &mut rune::Tx| s.set_peak_window(r),
        )
    }));
    let header = row()
        .key("activity/peaks/head")
        .w_full()
        .justify_between()
        .items_center()
        .gap(24.0)
        .flex_wrap()
        .child(
            row()
                .items_end()
                .gap(10.0)
                .child(text("peak days").font(theme::CAPTION).color(theme::dim()))
                .child(text("the five biggest days any one model has had").font(theme::CAPTION).color(theme::axis())),
        )
        .child(ranges);
    let section = col().key("activity/peaks").w_full().px(GUTTER).pt(50.0).child(header);
    if peaks.is_empty() {
        return section.child(text("no usage in this window").font(theme::BODY).color(theme::dim()).mt(28.0));
    }

    let n = peaks.len();
    let max_tokens = peaks.first().map_or(1, |p| p.tokens).max(1) as f32;
    let hovered = ui.peak.filter(|&i| i < n);
    let mut cols = row()
        .key("activity/peaks/cols")
        .w_full()
        .mt(28.0)
        .gap(PEAK_COL_GAP)
        .items_start()
        .on_hover_change(|s: &mut State, inside, _tx| {
            if !inside {
                s.activity.peak = None;
            }
        });

    // Largest first in the data; drawn lowest on the left to #1 on the right.
    for (pos, (i, peak)) in peaks.iter().enumerate().rev().enumerate() {
        let rank = i + 1;
        let top = i == 0;
        let on = hovered == Some(i);
        let c = tints.color(&peak.model);
        let (family, family_rank) = tints.of(&peak.model);

        let counted = s.counted(&format!("activity/peak/{i}"), peak.tokens as f64).round() as i64;
        let settled = format::tokens_split(peak.tokens);
        let shown = format::tokens_split(counted);
        let num_color = if top || on { theme::bright() } else { theme::text() };
        let num = figure(format!("activity/peak/{i}/num"), shown.0, settled.0, theme::PEAK_NUM, num_color);
        let num = if top { num.text_shadow(0.0, 0.0, 24.0, c) } else { num };
        let number = row()
            .items_end()
            .justify_center()
            .child(num)
            .child(text(settled.1).font(theme::PEAK_UNIT).color(theme::axis()).ml(3.0).mb(4.0));

        let h = ((peak.tokens as f32 / max_tokens) * PEAK_BAR_MAX).max(PEAK_BAR_MIN);
        let crest = if top { Color::WHITE } else { c };
        let bar = el().key(format!("activity/peak/bar/{}/{}/{}", window.label(), pos, peak.date))
            .w_full()
            .max_w(PEAK_BAR_W)
            .h(h)
            .corners([14.0, 14.0, 4.0, 4.0])
            .linear_gradient(PI, [(0.0, crest), (0.32, c.alpha(0.65)), (1.0, c.alpha(0.08))])
            .drop_shadow(0.0, -8.0, 44.0, c.alpha(if on { 0.6 } else { 0.35 }))
            .transition(Transition::move_edge(Edge::Bottom))
            .transition_motion(motion::GROW, Anim::INSTANT)
            .enter_delay(motion::GROW_SPREAD * pos as f32 / n as f32);

        let detail = match peak.cost_usd {
            Some(cost) => format!("{:.1}× its usual day · {} est.", peak.multiple, format::cost(Some(cost))),
            None => format!("{:.1}× its usual day", peak.multiple),
        };
        let model = peak.model.clone();
        let label = format!("{} · {}", peak.model, format::weekday_date(&peak.date));
        let column = col()
            .key(format!("activity/peak/col/{}", i))
            .grow(1.0)
            .w(0.0)
            .min_w(0.0)
            .items_center()
            .cursor(Cursor::Pointer)
            .role("button")
            .label(label)
            .on_press(move |s: &mut State| s.open_card(model.clone()))
            .on_hover_change(move |s: &mut State, inside, _tx| {
                if inside && s.activity.peak != Some(i) {
                    s.activity.peak = Some(i);
                }
            })
            .child(
                col()
                    .key(format!("activity/peak/top/{i}"))
                    .w_full()
                    .h(PEAK_H)
                    .justify_end()
                    .items_center()
                    .child(number.mb(16.0))
                    .child(bar),
            )
            .child(
                col()
                    .key(format!("activity/peak/meta/{i}"))
                    .items_center()
                    .mt(18.0)
                    .child(
                        text(format!("#{rank}"))
                            .font(theme::PEAK_RANK)
                            .color(if top { theme::bright() } else { theme::dim() }),
                    )
                    .child(
                        row()
                            .items_center()
                            .justify_center()
                            .gap(8.0)
                            .w_full()
                            .min_w(0.0)
                            .mt(10.0)
                            .child(
                                marks::family_fill(el(), family, family_rank)
                                    .size(7.0, 7.0)
                                    .radius(3.5)
                                    .drop_shadow(0.0, 0.0, 8.0, c),
                            )
                            .child(text(peak.model.clone()).font(theme::BODY).color(tints.text(&peak.model)).truncate().min_w(0.0)),
                    )
                    .child(
                        text(format::weekday_date(&peak.date))
                            .font(theme::MONO_SM)
                            .color(Color::srgb(0xc4c4c4))
                            .mt(9.0),
                    )
                    .child(text(detail).font(theme::LABEL).color(theme::dim()).w_full().wrap().mt(9.0).align(Align::Center)),
            );
        cols = cols.child(column);
    }

    let mut chart = el().key("activity/peaks/chart").w_full().child(cols);
    if let Some(i) = hovered {
        chart = chart.child(peak_tip(peaks, i, tints));
    }
    section.child(chart)
}

fn peak_tip(peaks: &[PeakDay], i: usize, tints: &Tints) -> El {
    let p = &peaks[i];
    let tip = columns::tip("activity/peaks", PEAK_TIP_W)
        .child(text(p.model.clone()).font(theme::LABEL).color(tints.text(&p.model)).truncate())
        .child(
            text(format!("{} tokens", format::tokens_exact(p.tokens)))
                .font(theme::SMALL_STAT)
                .color(theme::bright())
                .mt(5.0)
                .mb(9.0),
        );
    let mut lines = col().gap(5.0);
    if let Some(cost) = p.cost_usd {
        lines = lines.child(
            row()
                .justify_between()
                .gap(14.0)
                .child(text("est. cost").font(theme::LABEL).color(theme::soft()))
                .child(text(format::cost_exact(cost)).font(theme::MONO_SM).color(theme::text())),
        );
    }
    lines = lines.child(
        row()
            .justify_between()
            .gap(14.0)
            .child(text("usual day").font(theme::LABEL).color(theme::soft()))
            .child(text(format::tokens_exact(p.usual_day.round() as i64)).font(theme::MONO_SM).color(theme::text())),
    );
    let n = peaks.len();
    let pos = n - 1 - i;
    let x = (pos as f32 + 0.5) / n as f32;
    let tip = tip.child(lines);
    let tip = if x > 0.55 { tip.ml(-PEAK_TIP_W - 18.0) } else { tip.ml(18.0) };
    el().absolute_frac(x, 0.0).mt(10.0).inert().child(tip)
}

fn count_value(s: &State, key: &str, value: f64, show: fn(f64) -> String) -> El {
    figure(format!("{key}/v"), show(s.counted(key, value)), show(value), theme::RECORD_VALUE, theme::bright())
}

fn missing_value() -> El {
    text("—").font(theme::RECORD_VALUE).color(theme::mute())
}

fn record_item(
    label: &str,
    value: El,
    unit: &str,
    detail: String,
    icon: ActivityIcon,
    color: Color,
) -> El {
    let mut value_row = row().items_end().child(value);
    if !unit.is_empty() {
        value_row = value_row.child(text(unit.to_string()).font(theme::RECORD_UNIT).color(theme::axis()).ml(6.0).mb(3.0));
    }
    col()
        .key(format!("activity/record/{label}"))
        .grow(1.0)
        .w(0.0)
        .min_w(0.0)
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(glyphs::activity(icon, color, 18.0))
                .child(text(label.to_string()).font(theme::LABEL).color(theme::dim())),
        )
        .child(value_row.mt(12.0))
        .child(text(detail).font(theme::LABEL).color(theme::figure()).w_full().wrap().mt(9.0))
}

fn records(s: &State, page: &ActivityPage) -> El {
    let r = &page.records;
    let mut items: Vec<El> = Vec::with_capacity(8);

    let (value, unit, detail) = match &r.biggest_day {
        Some(x) => (
            count_value(s, "activity/record/day", x.tokens as f64, show_tokens),
            "tokens",
            format!("{} · {}", format::weekday_date(&x.date), plural(x.models as i64, "model", "models")),
        ),
        None => (missing_value(), "", "no usage yet".into()),
    };
    items.push(record_item(
        "biggest day",
        value,
        unit,
        detail,
        ActivityIcon::Peak,
        Color::srgb(0xff4d00),
    ));

    let (value, unit, detail) = match &r.biggest_week {
        Some(x) => (
            count_value(s, "activity/record/week", x.tokens as f64, show_tokens),
            "tokens",
            format!("week of {}", format::long_date(&x.start)),
        ),
        None => (missing_value(), "", "no usage yet".into()),
    };
    items.push(record_item(
        "biggest week",
        value,
        unit,
        detail,
        ActivityIcon::Bars,
        Color::srgb(0x00c2c2),
    ));

    let (value, unit, detail) = match &r.biggest_month {
        Some(x) => (
            count_value(s, "activity/record/month", x.tokens as f64, show_tokens),
            "tokens",
            format::month_year(&x.start),
        ),
        None => (missing_value(), "", "no usage yet".into()),
    };
    items.push(record_item(
        "biggest month",
        value,
        unit,
        detail,
        ActivityIcon::Calendar,
        Color::srgb(0x7c5cff),
    ));

    let (value, unit, detail) = match &r.most_calls {
        Some(x) => (
            count_value(s, "activity/record/calls", x.value as f64, show_count),
            if x.value == 1 { "call" } else { "calls" },
            format::weekday_date(&x.date),
        ),
        None => (missing_value(), "", "no calls yet".into()),
    };
    items.push(record_item(
        "most calls in a day",
        value,
        unit,
        detail,
        ActivityIcon::Zap,
        Color::srgb(0xff1f6f),
    ));

    let (value, unit, detail) = match &r.most_models {
        Some(x) => (
            count_value(s, "activity/record/models", x.value as f64, show_count),
            if x.value == 1 { "model" } else { "models" },
            format::weekday_date(&x.date),
        ),
        None => (missing_value(), "", "no usage yet".into()),
    };
    items.push(record_item(
        "most models in a day",
        value,
        unit,
        detail,
        ActivityIcon::Layers,
        Color::srgb(0xc8e600),
    ));

    let (value, unit, detail) = match &r.most_harnesses {
        Some(x) => (
            count_value(s, "activity/record/harnesses", x.value as f64, show_count),
            if x.value == 1 { "harness" } else { "harnesses" },
            format::weekday_date(&x.date),
        ),
        None => (missing_value(), "", "no usage yet".into()),
    };
    items.push(record_item(
        "most harnesses in a day",
        value,
        unit,
        detail,
        ActivityIcon::Wrench,
        Color::srgb(0x3d8eff),
    ));

    let (value, unit, detail) = match &r.longest_sitting {
        Some(x) => {
            let mut detail = format::weekday_date(&x.date);
            if let Some(project) = &x.project {
                detail.push_str(&format!(" · {project}"));
            }
            detail.push_str(&format!(" · {}", theme::source_label(&x.source)));
            (
                count_value(s, "activity/record/session", x.seconds as f64, show_duration),
                "",
                detail,
            )
        }
        None => (missing_value(), "", "no multi-call sessions yet".into()),
    };
    items.push(record_item(
        "longest session",
        value,
        unit,
        detail,
        ActivityIcon::Clock,
        Color::srgb(0x00c2c2),
    ));

    let (value, unit, detail) = match &r.latest_night {
        Some(x) => (
            text(clock(x.clock_minute)).font(theme::RECORD_VALUE).color(theme::bright()),
            "",
            format!("the night of {}", format::weekday_date(&x.night_of)),
        ),
        None => (missing_value(), "", "no night calls yet".into()),
    };
    items.push(record_item(
        "latest night",
        value,
        unit,
        detail,
        ActivityIcon::Moon,
        Color::srgb(0x3d8eff),
    ));

    let header = row()
        .key("activity/records/head")
        .w_full()
        .items_center()
        .child(
            row()
                .items_end()
                .gap(10.0)
                .child(text("personal records").font(theme::CAPTION).color(theme::dim()))
                .child(text("all time").font(theme::CAPTION).color(theme::axis())),
        );

    let mut rows = col().key("activity/records/grid").w_full().gap(36.0).mt(26.0);
    let mut items = items.into_iter();
    loop {
        let line: Vec<El> = items.by_ref().take(4).collect();
        if line.is_empty() {
            break;
        }
        rows = rows.child(row().w_full().gap(40.0).items_start().children(line));
    }

    col()
        .key("activity/records")
        .w_full()
        .px(GUTTER)
        .pt(56.0)
        .pb(60.0)
        .child(header)
        .child(rows)
}
