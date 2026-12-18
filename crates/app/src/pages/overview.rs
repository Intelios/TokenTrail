//! The overview: the range's total as one huge number, its four companions,
//! the glowing daily chart, then top models, harnesses and when you work.

use rune::{Color, Cx, El, Spring, col, row, text};
use rune_kit::{Kit, RollingText};
use tt_core::pages::overview::{OverviewPage, Range};

use crate::format;
use crate::service::Status;
use crate::shell::{dot, nav_word, rise};
use crate::state::State;
use crate::theme::{self, GUTTER};
use crate::widgets::{bars, glow_chart, ring, work_grid};

/// Numbers roll to new values on this: quick, no overshoot.
const ROLL: Spring = Spring::new(0.6, 0.0);

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let Some(page) = s.overview.as_deref() else {
        return waiting(s);
    };
    let kit = Kit::neutral(true);
    col()
        .key("overview")
        .w_full()
        .child(rise(hero(s, page, &kit), 0))
        .child(rise(glow_chart::view(page, s.hover), 1))
        .child(rise(legend(page), 2))
        .child(rise(
            row()
                .key("overview/lower")
                .w_full()
                .px(GUTTER)
                .pt(64.0)
                .pb(72.0)
                .gap(72.0)
                .items_start()
                .child(section("top models", bars::view(&page.top_models)))
                .child(section("harnesses", ring::view(&page.sources)))
                .child(section(
                    "when you work",
                    col().child(work_grid::view(&page.work)).child(
                        text(match page.busiest {
                            Some(b) => format!("busiest · {}", format::busiest(b.weekend, b.start_hour, b.hours)),
                            None => String::new(),
                        })
                        .font(theme::CAPTION)
                        .color(theme::dim())
                        .mt(20.0),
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

fn hero(s: &State, page: &OverviewPage, kit: &Kit) -> El {
    let ranges = row().gap(10.0).children(Range::ALL.map(|r| {
        nav_word(format!("range/{}", r.label()), r.label(), s.range == r, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            s.set_range(r)
        })
    }));
    let (num, unit) = format::tokens_split(page.total_tokens);
    let total = row()
        .key("hero/total")
        .items_end()
        .mt(10.0)
        .child(theme::glow(
            RollingText::new("hero/num", num)
                .value(page.total_tokens as f64)
                .font(theme::HERO)
                .color(theme::bright())
                .spring(ROLL)
                .build(kit),
            Color::WHITE.alpha(0.16),
            48.0,
        ))
        .child(text(unit).font(theme::HERO_UNIT).color(theme::dim()).ml(10.0).mb(14.0));

    let stat = |key: &str, value: String, v: f64, label: &str| {
        col()
            .key(format!("stat/{key}"))
            .child(
                RollingText::new(format!("stat/{key}/value"), value)
                    .value(v)
                    .font(theme::STAT)
                    .color(theme::bright())
                    .spring(ROLL)
                    .build(kit),
            )
            .child(text(label.to_string()).font(theme::LABEL).color(theme::dim()).mt(10.0))
    };

    row()
        .key("hero")
        .w_full()
        .px(GUTTER)
        .pt(60.0)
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
                .child(stat("cost", format::cost(page.cost_usd), page.cost_usd.unwrap_or(0.0), "est. cost"))
                .child(stat("requests", format::grouped(page.requests), page.requests as f64, "requests"))
                .child(stat("cache", format::percent(page.cache_served), page.cache_served, "cache served"))
                .child(stat(
                    "streak",
                    format!("{}d", page.current_streak),
                    page.current_streak as f64,
                    "streak",
                )),
        )
}

fn legend(page: &OverviewPage) -> El {
    let all = row()
        .items_center()
        .gap(8.0)
        .child(theme::glow(
            rune::el().w(14.0).h(2.0).radius(2.0).fill(Color::WHITE),
            Color::WHITE,
            8.0,
        ))
        .child(text("all").font(theme::LABEL).color(theme::dim()));
    row()
        .key("legend")
        .px(GUTTER)
        .pt(14.0)
        .gap(26.0)
        .child(all)
        .children(page.sources.iter().take(glow_chart::MAX_LINES).map(|s| {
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
        .child(text(title.to_string()).font(theme::CAPTION).color(theme::dim()).mb(22.0))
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
