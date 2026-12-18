//! Tokens by month (by week over a short range), as the Trends mockup draws
//! them: a bar per month in its top model's colour, fading to the floor, its
//! total over it and its top model and cost under it. The best full month is
//! white-topped; the month under way carries a ghost of where it is headed.

use std::f32::consts::PI;

use rune::{Align, Anim, Color, Edge, El, Transition, col, el, row, text};
use tt_core::pages::trends::{Bucket, TrendsPage};

use crate::format;
use crate::motion;
use crate::shell::{dot, figure};
use crate::state::State;
use crate::theme::{self, GUTTER};
use crate::widgets::columns;
use crate::widgets::marks::Tints;

const H: f32 = 214.0;
const BAR_H: f32 = 178.0;
const BAR_W: f32 = 64.0;
const TIP_W: f32 = 230.0;

fn set_bucket(s: &mut State, b: Option<usize>) {
    if s.trends.bucket != b {
        s.trends.bucket = b;
    }
}

fn label(page: &TrendsPage, i: usize) -> String {
    let b = &page.buckets[i];
    if page.weeks {
        format::short_date(&b.first)
    } else if i == 0 || &b.first[5..7] == "01" {
        format!("{} {}", format::month(&b.first), &b.first[..4])
    } else {
        format::month(&b.first).to_string()
    }
}

/// A model's name under its month, as the mockup writes it: Claude's
/// models without "claude-", since the colour already says so.
fn short(model: &str) -> &str {
    model.strip_prefix("claude-").unwrap_or(model)
}

fn title(page: &TrendsPage, b: &Bucket) -> String {
    if page.weeks { format!("week of {}", format::long_date(&b.first)) } else { format::month_year(&b.first) }
}

pub fn view(s: &State, page: &TrendsPage, tints: &Tints) -> El {
    let ui = &s.trends;
    let buckets = &page.buckets;
    let mut header = row()
        .key("months/head")
        .w_full()
        .justify_between()
        .items_end()
        .child(crate::pages::model_card::heading(if page.weeks { "by week" } else { "by month" }));
    if let Some(best) = page.best.map(|i| &buckets[i]) {
        let what = if page.weeks { "best week" } else { "best month" };
        let when = if page.weeks { format!("w/c {}", format::short_date(&best.first)) } else { title(page, best) };
        let v = best.tokens as f64;
        let shown = |x: f64| format::tokens(x.round() as i64);
        header = header.child(
            row()
                .items_end()
                .gap(6.0)
                .child(text(format!("{what} ·")).font(theme::LABEL).color(theme::dim()))
                .child(text(when).font(theme::LABEL).color(theme::bright()))
                .child(text("·").font(theme::LABEL).color(theme::dim()))
                .child(figure("trends/best/value", shown(s.counted("trends/best", v)), shown(v), theme::MONO, theme::bright())),
        );
    }
    let section = col().key("months").w_full().px(GUTTER).pt(56.0).pb(56.0).child(header);
    if buckets.is_empty() {
        return section;
    }

    let n = buckets.len();
    let gap = if n > 12 { 10.0 } else { 16.0 };
    let top = buckets.iter().map(|b| b.tokens.max(b.pace.unwrap_or(0))).max().unwrap_or(1).max(1) as f32;
    let hover = ui.bucket.filter(|&i| i < n);
    let height = |v: i64| (v as f32 / top * BAR_H).max(3.0);

    let mut cols = row().key("months/cols").w_full().h(H).mt(20.0).gap(gap).clip_y().on_hover_change(|s: &mut State, inside, _tx| {
        if !inside {
            set_bucket(s, None);
        }
    });
    for (i, b) in buckets.iter().enumerate() {
        let best = page.best == Some(i);
        let lead = b.top.first().map(|t| t.0.as_str()).unwrap_or("");
        let mut c = tints.color(lead);
        if hover == Some(i) {
            c = c.mix(Color::WHITE, 0.2);
        }
        let h = height(b.tokens);
        let box_h = height(b.tokens.max(b.pace.unwrap_or(0)));
        let mut bar_box = el().w_full().max_w(BAR_W).h(box_h);
        if b.pace.is_some() {
            bar_box = bar_box.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h(box_h)
                    .corners([9.0, 9.0, 3.0, 3.0])
                    .linear_gradient(PI, [(0.0, Color::WHITE.alpha(0.13)), (0.7, Color::WHITE.alpha(0.03)), (1.0, Color::TRANSPARENT)]),
            );
        }
        let crest = if best { Color::WHITE } else { c };
        if b.tokens > 0 {
            bar_box = bar_box.child(
            el().key(format!("months/bar/{}", b.first))
                .absolute(0.0, box_h - h)
                .w_full()
                .h(h)
                .corners([9.0, 9.0, 3.0, 3.0])
                .linear_gradient(PI, [(0.0, crest), (0.45, c.alpha(0.53)), (1.0, c.alpha(0.08))])
                .drop_shadow(0.0, -4.0, 18.0, c.alpha(0.45))
                .opacity(if b.partial && b.pace.is_none() { 0.5 } else { 1.0 })
                .transition(Transition::move_edge(Edge::Bottom))
                .transition_motion(motion::GROW, Anim::INSTANT)
                .enter_delay(motion::GROW_SPREAD * i as f32 / n as f32),
            );
        }
        let total = text(if b.tokens > 0 { format::tokens(b.tokens) } else { "–".into() }).font(theme::MONO_XS).mb(8.0);
        let total = if best {
            total.color(theme::bright()).text_shadow(0.0, 0.0, 10.0, c)
        } else {
            total.color(theme::figure())
        };
        cols = cols.child(
            col()
                .key(format!("months/col/{}", b.first))
                .grow(1.0)
                .w(0.0)
                .min_w(0.0)
                .h(H)
                .justify_end()
                .items_center()
                .child(total)
                .child(bar_box)
                .on_hover_change(move |s: &mut State, inside, _tx| {
                    if inside {
                        set_bucket(s, Some(i));
                    }
                }),
        );
    }
    let mut chart = el().key("months/chart").w_full().child(cols);
    if let Some(i) = hover {
        chart = chart.child(tooltip(page, i, tints));
    }

    let labels = row().key("months/labels").w_full().mt(12.0).gap(gap).children(buckets.iter().enumerate().map(|(i, b)| {
        let lead = b.top.first().map(|t| t.0.as_str()).unwrap_or("");
        col()
            .grow(1.0)
            .w(0.0)
            .min_w(0.0)
            .items_center()
            .child(text(label(page, i)).font(theme::LABEL).color(if b.current { theme::bright() } else { Color::srgb(0xc4c4c4) }))
            .child(text(short(lead).to_string()).font(theme::TAG).color(tints.text(lead)).truncate().align(Align::Center).w_full().mt(6.0))
            .child(text(if b.tokens > 0 { format::cost(Some(b.cost_usd)) } else { "—".into() }).font(theme::MONO_XS).color(theme::axis()).mt(5.0))
    }));
    section.child(chart).child(labels)
}

/// The hovered month: its total, where it is headed, its top three models'
/// shares and what it cost.
fn tooltip(page: &TrendsPage, i: usize, tints: &Tints) -> El {
    let b = &page.buckets[i];
    let when = match (b.partial, b.current) {
        (true, true) => " · so far",
        (true, false) => " · partial",
        _ => "",
    };
    let mut tip = columns::tip("months", TIP_W)
        .child(text(format!("{}{when}", title(page, b))).font(theme::LABEL).color(theme::dim()))
        .child(text(format!("{} tokens", format::tokens_exact(b.tokens))).font(theme::SMALL_STAT).color(theme::bright()).mt(5.0).mb(10.0));
    if let Some(pace) = b.pace {
        tip = tip.child(text(format!("on pace for {}", format::tokens_exact(pace))).font(theme::LABEL).color(theme::soft()).mt(-4.0).mb(10.0));
    }
    let mut lines = col().gap(6.0);
    for (model, tokens) in &b.top {
        let c = tints.color(model);
        lines = lines.child(
            row()
                .items_center()
                .gap(8.0)
                .child(dot(6.0, c).drop_shadow(0.0, 0.0, 6.0, c))
                .child(text(model.clone()).font(theme::LABEL).color(tints.text(model)).truncate().grow(1.0).min_w(0.0))
                .child(text(format::share(*tokens as f64 / b.tokens.max(1) as f64)).font(theme::MONO_SM).color(theme::text()).ml(18.0)),
        );
    }
    lines = lines.child(
        row()
            .justify_between()
            .mt(4.0)
            .child(text("est. cost").font(theme::LABEL).color(theme::figure()))
            .child(text(format::cost(Some(b.cost_usd))).font(theme::MONO_SM).color(theme::text())),
    );
    let x = (i as f32 + 0.5) / page.buckets.len() as f32;
    let tip = tip.child(lines);
    let tip = if x > 0.6 { tip.ml(-TIP_W - 26.0) } else { tip.ml(26.0) };
    el().absolute_frac(x, 0.0).mt(20.0).inert().child(tip)
}
