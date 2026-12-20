//! The overview: the range's total as one huge number, its four companions,
//! the glowing daily chart, then top models, harnesses and when you work.

use rune::{Color, Cx, El, col, row, text};
use tt_core::pages::overview::{OverviewPage, Range};

use crate::format;
use crate::service::Status;
use crate::shell::{dot, figure, nav_word, rise};
use crate::state::State;
use crate::theme::{self, GUTTER};
use crate::widgets::{bars, daily_stack, ring, work_grid};

/// Everything on the overview besides the chart's plot, in points: the header
/// and hero above it, the margin and date axis around it, the legend under it
/// and the three lower sections. An 800 pt window fits whole with the chart at
/// its smallest height; extra window height grows the daily columns, as TT1's did.
const OUTSIDE_CHART: f32 = 521.0;
const MIN_CHART: f32 = 278.0;

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let Some(page) = s.overview.as_deref() else {
        return waiting(s);
    };
    let (_, window_h) = cx.window_size();
    let chart_h = (window_h - OUTSIDE_CHART).clamp(MIN_CHART, 900.0);
    col()
        .key("overview")
        .w_full()
        .child(rise(hero(s, page), 0))
        .child(rise(daily_stack::view(page, s.hover, chart_h), 1))
        .child(rise(legend(page), 2))
        .child(rise(
            row()
                .key("overview/lower")
                .w_full()
                .px(GUTTER)
                .pt(16.0)
                .pb(16.0)
                .gap(72.0)
                .items_start()
                .child(section("top models", bars::view(&page.top_models, s)))
                .child(section("harnesses", ring::view(&page.sources, s)))
                .child(section(
                    "when you work",
                    col().child(work_grid::view(&page.work)).child(
                        text(match page.busiest {
                            Some(b) => format!("busiest · {}", format::busiest(b.weekend, b.start_hour, b.hours)),
                            None => String::new(),
                        })
                        .font(theme::CAPTION)
                        .color(theme::dim())
                        .mt(12.0),
                    ),
                )),
            3,
        ))
}

fn range_text(r: Range) -> &'static str {
    match r {
        Range::D7 => "last 7 days",
        Range::D30 => "last 30 days",
        Range::D90 => "last 90 days",
        Range::Y1 => "last year",
        Range::All => "all time",
    }
}

fn hero(s: &State, page: &OverviewPage) -> El {
    let ranges = row().gap(10.0).children(Range::ALL.map(|r| {
        nav_word(format!("range/{}", r.label()), r.label(), s.range == r, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            s.set_range(r)
        })
    }));
    let (num, unit) = format::tokens_split(s.counted("hero/tokens", page.total_tokens as f64).round() as i64);
    let settled = format::tokens_split(page.total_tokens).0;
    let total = row()
        .key("hero/total")
        .items_end()
        .mt(10.0)
        .child(theme::glow(figure("hero/num", num, settled, theme::HERO, theme::bright()), Color::WHITE.alpha(0.16), 48.0))
        .child(text(unit).font(theme::HERO_UNIT).color(theme::dim()).ml(10.0).mb(14.0));

    // Each figure counts where it stands (`State::counted`), in its format.
    let stat = |key: &str, v: f64, show: fn(f64) -> String, label: &str| {
        let shown = show(s.counted(&format!("stat/{key}"), v));
        col()
            .key(format!("stat/{key}"))
            .child(figure(format!("stat/{key}/value"), shown, show(v), theme::STAT, theme::bright()))
            .child(text(label.to_string()).font(theme::LABEL).color(theme::dim()).mt(10.0))
    };

    row()
        .key("hero")
        .w_full()
        .px(GUTTER)
        .pt(16.0)
        .pb(8.0)
        .items_end()
        .justify_between()
        .gap(56.0)
        .child(
            col()
                .child(
                    row()
                        .items_center()
                        .gap(24.0)
                        .child(
                            text(format!("tokens · {}", range_text(s.range)))
                                .font(theme::CAPTION)
                                .color(theme::dim()),
                        )
                        .child(ranges),
                )
                .child(total),
        )
        .child(
            row()
                .key("hero/stats")
                .gap(56.0)
                .pb(10.0)
                .child(if page.cost_usd.is_some() {
                    stat("cost", page.cost_usd.unwrap_or(0.0), |v| format::cost(Some(v)), "est. cost")
                } else {
                    stat("cost", 0.0, |_| format::cost(None), "est. cost")
                })
                .child(stat("requests", page.requests as f64, |v| format::grouped(v.round() as i64), "requests"))
                .child(stat("cache", page.cache_served, format::percent, "cache served"))
                .child(stat("streak", page.current_streak as f64, |v| format!("{}d", v.round() as i64), "streak")),
        )
}

/// The figures that count when the page arrives or moves, by key.
pub fn figures(page: &OverviewPage) -> Vec<(String, f64)> {
    let mut f = vec![
        ("hero/tokens".to_string(), page.total_tokens as f64),
        ("stat/cost".to_string(), page.cost_usd.unwrap_or(0.0)),
        ("stat/requests".to_string(), page.requests as f64),
        ("stat/cache".to_string(), page.cache_served),
        ("stat/streak".to_string(), page.current_streak as f64),
    ];
    f.extend(page.top_models.iter().map(|m| (format!("model/{}", m.model), m.tokens as f64)));
    f.extend(page.sources.iter().map(|x| (format!("source/{}", x.source), x.share)));
    f
}

/// Every harness in the stack, in its order (the biggest first, lowest).
fn legend(page: &OverviewPage) -> El {
    row()
        .key("legend")
        .px(GUTTER)
        .ml(56.0)
        .pt(8.0)
        .gap(26.0)
        .flex_wrap()
        .children(page.sources.iter().map(|s| {
            let color = theme::source_color(&s.source);
            row()
                .key(format!("legend/{}", s.source))
                .items_center()
                .gap(8.0)
                .child(theme::glow(dot(6.0, color), color, 8.0))
                .child(text(theme::source_label(&s.source)).font(theme::LABEL).color(theme::dim()))
        }))
}

fn section(title: &str, body: El) -> El {
    col()
        .key(format!("section/{title}"))
        .grow(1.0)
        .min_w(0.0)
        .child(text(title.to_string()).font(theme::CAPTION).color(theme::dim()).mb(10.0))
        .child(body)
}

/// Before the first snapshot: a quiet line where the numbers will be.
pub fn waiting(s: &State) -> El {
    let line = match &s.status {
        Status::Importing => "bringing over your tokentrail history…".to_string(),
        Status::Upgrading => "updating your history…".to_string(),
        Status::Failed(e) => format!("couldn't open your history: {e}"),
        _ => match &s.error {
            Some(e) => format!("couldn't read your history: {e}"),
            None => String::new(),
        },
    };
    col()
        .key("overview")
        .w_full()
        .px(GUTTER)
        .pt(60.0)
        .child(text(line).font(theme::BODY).color(theme::dim()))
}
