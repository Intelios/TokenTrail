//! Trends: who has held each of the all-time big 6 seats and for how long,
//! each model's (or harness's) share of the tokens over time, and the
//! tokens month by month. The seats are always all time; the range zooms
//! their axis and decides what the share and months cover.

use rune::{Color, Cx, El, col, row, text};
use tt_core::pages::overview::Range;
use tt_core::pages::trends::TrendsPage;

use crate::format;
use crate::pages::models::range_text;
use crate::pages::overview::waiting;
use crate::shell::{nav_word, rise};
use crate::state::{Page, State, TREND_RANGES};
use crate::theme::{self, GUTTER};
use crate::widgets::marks::Tints;
use crate::widgets::{months, ridge, seats};

/// The figures that count in, by key (as the views read them).
pub fn figures(page: &TrendsPage) -> Vec<(String, f64)> {
    let mut out = vec![("trends/holders".to_string(), page.holders as f64), ("trends/takeovers".to_string(), page.takeovers as f64)];
    if let Some(best) = page.best {
        out.push(("trends/best".to_string(), page.buckets[best].tokens as f64));
    }
    out
}

/// Models coloured by all-time rank, as everywhere else.
fn tints(page: &TrendsPage) -> Tints {
    Tints::new(page.model_order.iter().map(String::as_str))
}

/// The colour the page washes its corner in: the model holding #1.
pub fn wash(s: &State) -> Option<Color> {
    if s.page != Page::Trends {
        return None;
    }
    let page = s.trends.page.as_deref()?;
    let holder = page.seats.first()?.runs.last()?;
    Some(tints(page).color(&holder.model))
}

fn range_label(r: Range) -> &'static str {
    match r {
        Range::Y1 => "1 year",
        r => r.label(),
    }
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let Some(page) = s.trends.page.as_deref() else {
        return waiting(s);
    };
    let tints = tints(page);
    let page_el = col().key("trends").w_full().child(rise(head(s, page), 0));
    if page.first.is_none() {
        return page_el.child(text("no usage recorded yet").font(theme::BODY).color(theme::dim()).px(GUTTER).pt(46.0));
    }
    page_el
        .child(rise(seats::view(s, page, &tints), 1))
        .child(rise(ridge::view(s, page, &tints), 2))
        .child(rise(months::view(s, page, &tints), 3))
}

/// "8 months · 65 models · since 23 apr 2026" over all time; the range
/// and its models otherwise.
fn sub(page: &TrendsPage) -> String {
    let models = format!("{} model{}", page.models_used, if page.models_used == 1 { "" } else { "s" });
    match (page.range, page.first.as_deref()) {
        (Range::All, Some(first)) => {
            let months = (page.span as f64 / 30.44).round() as i64;
            let span = if months >= 2 { format!("{months} months") } else { format!("{} days", page.span) };
            format!("{span} · {models} · since {}", format::long_date(first))
        }
        (range, _) => format!("{} · {models}", range_text(range)),
    }
}

fn head(s: &State, page: &TrendsPage) -> El {
    let ui = &s.trends;
    let ranges = row().gap(10.0).children(TREND_RANGES.map(|r| {
        nav_word(format!("trends/range/{}", r.label()), range_label(r), ui.range == r, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            if s.trends.range != r {
                s.trends.range = r;
                s.trends.unhover();
            }
        })
    }));
    row()
        .key("trends/head")
        .w_full()
        .px(GUTTER)
        .pt(40.0)
        .items_end()
        .justify_between()
        .gap(40.0)
        .child(
            col()
                .child(text("trends").font(theme::TITLE).color(theme::bright()).text_shadow(0.0, 0.0, 40.0, Color::WHITE.alpha(0.14)))
                .child(text(sub(page)).font(theme::CAPTION).color(theme::soft()).mt(10.0)),
        )
        .child(ranges.pb(2.0))
}
