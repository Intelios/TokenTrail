//! A model's card: its headline numbers for the range, its record, the daily
//! chart, where it ran (harnesses, token mix, projects) and what it earned.

use std::borrow::Cow;
use std::hash::{Hash, Hasher};

use rune::{Align, Color, Cursor, Cx, El, GridTrack, col, el, row, text};
use tt_core::pages::model_card::ModelCard;

use crate::format;
use crate::pages::models::range_text;
use crate::pages::overview::waiting;
use crate::shell::{figure, nav_word, rise};
use crate::state::{CardUi, MODEL_RANGES, ProjectSort, State};
use crate::theme::{self, GUTTER};
use crate::widgets::daily_bars::{self, Layers, Series};
use crate::widgets::glyphs::{self, Fact};
use crate::widgets::marks::{self, Tints};

const PROJECT_ROW: f32 = 36.0;

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let Some(ui) = s.models.card.as_ref() else { return waiting(s) };
    let Some(card) = s.models.card_page() else {
        if s.models.card_missing() {
            return missing(&ui.model);
        }
        return waiting(s);
    };
    // The model's colour is the one it has on the list.
    let tints = Tints::new(s.models.page.iter().flat_map(|p| p.rows.iter().map(|r| r.model.as_str())));
    let (family, rank) = tints.of(&card.model);
    let color = theme::family_color(family, rank);
    let text_color = theme::family_text(family, rank);
    col()
        .key("card")
        .w_full()
        .child(rise(head(ui, card, family, rank, color, text_color), 0))
        .child(rise(numbers(s, ui, card, color), 1))
        .child(rise(facts(card, color), 2))
        .child(rise(daily(ui, card, color, text_color), 3))
        .child(rise(
            row()
                .key("card/lower")
                .w_full()
                .px(GUTTER)
                .pt(46.0)
                .gap(64.0)
                .items_start()
                .child(col().key("card/harnesses").grow(1.0).min_w(0.0).child(harnesses(card)).child(mix(card)))
                .child(col().key("card/projects").grow(1.6).min_w(0.0).child(projects(s, ui, card))),
            4,
        ))
        .child(rise(achievements(card), 5))
}

fn missing(model: &str) -> El {
    col()
        .key("card/missing")
        .px(GUTTER)
        .pt(40.0)
        .gap(14.0)
        .child(back())
        .child(text(model.to_string()).font(theme::CARD_TITLE).color(theme::bright()))
        .child(text("nothing recorded for this model").font(theme::CAPTION).color(theme::dim()))
}

fn back() -> El {
    text("← all models")
        .key("card/back")
        .font(theme::CAPTION)
        .color(theme::dim())
        .hover_brightness(1.5)
        .cursor(Cursor::Pointer)
        .role("link")
        .on_press(|s: &mut State, tx: &mut rune::Tx| s.close_card(tx))
}

fn head(ui: &CardUi, card: &ModelCard, family: &str, rank: usize, color: Color, text_color: Color) -> El {
    let n = card.harnesses.len();
    let mut sub = format!("{} calls across {} harness{}", format::grouped(card.calls), n, if n == 1 { "" } else { "es" });
    sub.push_str(" · ");
    let since = card.first_ts.map(|t| format!(" · since {}", format::moment(t).split(',').next().unwrap_or_default())).unwrap_or_default();
    let ranges = row().gap(10.0).children(MODEL_RANGES.map(|r| {
        nav_word(format!("card/range/{}", r.label()), r.label(), ui.range == r, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            if let Some(card) = s.models.card.as_mut() {
                card.range = r;
            }
        })
    }));
    let dot = marks::family_fill(el(), family, rank).size(14.0, 14.0).radius(7.0).drop_shadow(0.0, 0.0, 18.0, color);
    row()
        .key("card/head")
        .w_full()
        .px(GUTTER)
        .pt(30.0)
        .items_end()
        .justify_between()
        .gap(40.0)
        .child(
            col()
                .min_w(0.0)
                .child(back())
                .child(
                    row()
                        .items_center()
                        .gap(16.0)
                        .mt(14.0)
                        .child(dot)
                        .child(
                            text(card.model.clone())
                                .font(theme::CARD_TITLE)
                                .color(theme::bright())
                                .text_shadow(0.0, 0.0, 36.0, color)
                                .truncate(),
                        ),
                )
                .child(
                    row()
                        .mt(14.0)
                        .child(text(sub).font(theme::BODY).color(theme::soft()))
                        .child(
                            text(format!("{} family", family.to_lowercase()))
                                .key("card/family-link")
                                .font(theme::BODY)
                                .color(text_color)
                                .hover_brightness(1.4)
                                .cursor(Cursor::Pointer)
                                .role("link")
                                .on_press({
                                    let name = family.to_string();
                                    move |s: &mut State, _: &mut rune::Tx| s.open_family(name.clone())
                                }),
                        )
                        .child(text(since).font(theme::BODY).color(theme::soft())),
                ),
        )
        .child(ranges.pb(2.0))
}

/// The figures that count when the card opens or its range moves, by key.
pub fn figures(card: &ModelCard) -> Vec<(String, f64)> {
    vec![
        ("card/tokens".to_string(), card.tokens as f64),
        ("card/stat/cost".to_string(), card.cost_usd.unwrap_or(0.0)),
        ("card/stat/calls".to_string(), card.calls as f64),
        ("card/stat/avg".to_string(), avg_per_day(card) as f64),
        ("card/stat/share".to_string(), card.share * 100.0),
    ]
}

fn avg_per_day(card: &ModelCard) -> i64 {
    if card.active_days > 0 { card.tokens / card.active_days } else { 0 }
}

fn numbers(s: &State, ui: &CardUi, card: &ModelCard, color: Color) -> El {
    let (num, unit) = format::tokens_split(s.counted("card/tokens", card.tokens as f64).round() as i64);
    let avg = avg_per_day(card);
    let per_m = match card.cost_usd {
        Some(c) if card.tokens > 0 => format!("{} per million", format::cost(Some(c / card.tokens as f64 * 1e6))),
        _ => "not priced".into(),
    };
    // Each figure counts where it stands (`State::counted`), in its format.
    let stat = |key: &str, v: f64, show: &dyn Fn(f64) -> String, label: String| {
        let shown = show(s.counted(&format!("card/stat/{key}"), v));
        col()
            .key(format!("card/stat/{key}"))
            .child(figure(format!("card/stat/{key}/value"), shown, show(v), theme::CARD_STAT, theme::bright()))
            .child(text(label).font(theme::LABEL).color(theme::dim()).mt(9.0))
    };
    row()
        .key("card/numbers")
        .w_full()
        .px(GUTTER)
        .pt(38.0)
        .items_end()
        .justify_between()
        .gap(40.0)
        .child(
            col()
                .key("card/tokens")
                .child(
                    row()
                        .items_end()
                        .child(figure("card/tokens/value", num, format::tokens_split(card.tokens).0, theme::CARD_HERO, theme::bright()))
                        .child(text(unit).font(theme::CARD_UNIT).color(theme::soft()).ml(6.0).mb(6.0)),
                )
                .child(text(format!("tokens · {}", range_text(ui.range))).font(theme::LABEL).color(theme::dim()).mt(10.0)),
        )
        .child(stat(
            "cost",
            card.cost_usd.unwrap_or(0.0),
            &|v| format::cost(card.cost_usd.map(|_| v)),
            format!("est. cost · {per_m}"),
        ))
        .child(stat(
            "calls",
            card.calls as f64,
            &|v| format::grouped(v.round() as i64),
            format!("calls · {} sessions", format::grouped(card.sessions)),
        ))
        .child(stat("avg", avg as f64, &|v| format::tokens(v.round() as i64), format!("a day · {} active days", card.active_days)))
        .child(
            row()
                .key("card/share")
                .items_center()
                .gap(12.0)
                .child(glyphs::share_ring(card.share, color))
                .child(stat("share", card.share * 100.0, &|v| format!("{v:.1}%"), "of all your tokens".into())),
        )
}

fn facts(card: &ModelCard, color: Color) -> El {
    let now = jiff::Timestamp::now().as_millisecond();
    let streak = match (card.current_streak, card.longest_streak) {
        (0, best) => format!("{best}d best"),
        (cur, best) => format!("{cur}d now · {best}d best"),
    };
    let peak = card
        .peak
        .and_then(|p| card.days.get(p))
        .map(|d| format!("{} · {}", format::short_date(&d.date), format::tokens(d.tokens)))
        .unwrap_or_else(|| "—".into());
    let items = [
        ("first", Fact::FirstRecorded, "first recorded", card.first_ts.map(format::moment).unwrap_or_else(|| "—".into())),
        ("last", Fact::LastUsed, "last used", card.last_ts.map(|t| format::ago(t, now)).unwrap_or_else(|| "—".into())),
        ("streak", Fact::Streak, "streak", streak),
        (
            "big6",
            Fact::Big6(card.in_big6),
            "time in the big 6",
            if card.big6_days > 0 { format!("{} days", card.big6_days) } else { "not yet".into() },
        ),
        ("peak", Fact::PeakDay, "peak day", peak),
    ];
    row().key("card/facts").w_full().px(GUTTER).pt(32.0).justify_between().gap(32.0).children(items.into_iter().map(
        |(key, kind, label, value)| {
            row()
                .key(format!("card/fact/{key}"))
                .items_center()
                .gap(10.0)
                .child(glyphs::fact(kind, color))
                .child(
                    col()
                        .child(text(label).font(theme::LABEL).color(theme::dim()))
                        .child(text(value).font(theme::CAPTION).color(theme::text()).mt(4.0)),
                )
        },
    ))
}

/// A chart layer's switch: a short line in the layer's colour before the word.
fn layer_switch(key: &str, label: &str, on: bool, swatch: Color, glow: Color, pick: fn(&mut CardUi)) -> El {
    row()
        .key(format!("card/layer/{key}"))
        .items_start()
        .child(el().w(14.0).h(2.0).radius(2.0).fill(swatch).drop_shadow(0.0, 0.0, 6.0, glow).mt(11.0).mr(3.0))
        .child(nav_word(format!("card/layer/{key}/word"), label, on, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            if let Some(card) = s.models.card.as_mut() {
                pick(card);
            }
        }))
}

fn daily(ui: &CardUi, card: &ModelCard, color: Color, text_color: Color) -> El {
    col()
        .key("card/daily")
        .w_full()
        .px(GUTTER)
        .pt(46.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(text("daily tokens").font(theme::CAPTION).color(theme::dim()))
                .child(
                    row()
                        .gap(22.0)
                        .child(layer_switch("cum", "running total", ui.running_total, text_color, color, |c| {
                            c.running_total = !c.running_total
                        }))
                        .child(layer_switch("roll", "7-day average", ui.rolling, Color::WHITE, Color::WHITE, |c| c.rolling = !c.rolling)),
                ),
        )
        .child(daily_bars::view(
            &Series {
                days: &card.days,
                columns: card.columns(),
                peak: card.peak,
                range: card.range,
                set_hover,
                detail: None,
            },
            color,
            text_color,
            Layers { running_total: ui.running_total, rolling: ui.rolling },
            ui.hover,
        ))
}

fn set_hover(s: &mut State, k: Option<usize>) {
    if let Some(card) = s.models.card.as_mut()
        && card.hover != k
    {
        card.hover = k;
    }
}

pub(crate) fn heading(label: &str) -> El {
    text(label.to_string()).font(theme::CAPTION).color(theme::dim())
}

pub(crate) fn th(label: &str, align: Align) -> El {
    text(label.to_string()).font(theme::LABEL).color(theme::axis()).align(align).w_full().px(10.0).pb(10.0)
}

pub(crate) fn td(value: String, lead: bool) -> El {
    let t = text(value).align(Align::End).w_full().px(10.0).py(9.0);
    if lead { t.font(theme::MONO_CELL).color(theme::bright()) } else { t.font(theme::MONO_SM).color(theme::dim()) }
}

fn harnesses(card: &ModelCard) -> El {
    let total = card.tokens.max(1) as f32;
    let cols = [44.0, 20.0, 18.0, 18.0].map(|w| GridTrack::new(0.0, w));
    let bar = row().key("card/harnesses/bar").w_full().h(6.0).gap(3.0).mb(16.0).children(card.harnesses.iter().map(|h| {
        let color = theme::source_color(&h.source);
        let fill = if h.source == "antigravity" {
            let [a, b, c] = theme::gemini_stops();
            el().linear_gradient(std::f32::consts::PI / 2.0, [(0.0, a), (0.5, b), (1.0, c)])
        } else {
            el().fill(color)
        };
        fill.key(format!("card/harnesses/bar/{}", h.source))
            .h(6.0)
            .radius(3.0)
            .w_frac((h.tokens as f32 / total - 0.004).max(0.004))
            .drop_shadow(0.0, 0.0, 12.0, color.alpha(0.7))
    }));
    let mut table = col()
        .key("card/harnesses/table")
        .w_full()
        .child(
            row()
                .grid_columns(&cols)
                .child(th("harness", Align::Start))
                .child(th("tokens", Align::End))
                .child(th("calls", Align::End))
                .child(th("est. cost", Align::End)),
        );
    for h in &card.harnesses {
        table = table.child(
            row()
                .key(format!("card/harness/{}", h.source))
                .grid_columns(&cols)
                .items_center()
                .radius(12.0)
                .hover_fill(Color::WHITE.alpha(0.04))
                .child(row().px(10.0).py(7.0).child(marks::capsule(&h.source, None)))
                .child(td(format::tokens(h.tokens), true))
                .child(td(format::grouped(h.calls), false))
                .child(td(format::cost(h.cost_usd), false)),
        );
    }
    col().key("card/harnesses/box").w_full().child(heading("harnesses").mb(14.0)).child(bar).child(table)
}

fn mix(card: &ModelCard) -> El {
    let parts = [
        ("cache read", card.cache_read_tokens, 0x00c2c2),
        ("cache write", card.cache_write_tokens, 0xc8e600),
        ("input", card.input_tokens, 0x3d8eff),
        ("output", card.output_tokens, 0xff1f6f),
    ];
    let total = parts.iter().map(|p| p.1).sum::<i64>().max(1) as f32;
    let shown: Vec<_> = parts.iter().filter(|p| p.1 > 0).collect();
    col()
        .key("card/mix")
        .w_full()
        .mt(34.0)
        .child(text("token mix").font(theme::LABEL).color(theme::axis()))
        .child(row().w_full().h(4.0).gap(2.0).mt(10.0).children(shown.iter().map(|(label, v, hex)| {
            el().key(format!("card/mix/bar/{label}")).h(4.0).radius(2.0).w_frac((*v as f32 / total - 0.003).max(0.003)).fill(Color::srgb(*hex))
        })))
        .child(row().gaps(6.0, 16.0).flex_wrap().mt(10.0).children(shown.iter().map(|(label, v, hex)| {
            row()
                .key(format!("card/mix/{label}"))
                .items_center()
                .gap(6.0)
                .child(el().size(5.0, 5.0).radius(2.5).fill(Color::srgb(*hex)))
                .child(text(label.to_string()).font(theme::LABEL).color(theme::dim()))
                .child(text(format::share(*v as f64 / total as f64)).font(theme::MONO_SM).color(theme::figure()))
        })))
}

/// The project rows in view order: most tokens first, or most recent.
fn project_order(s: &State) -> Vec<usize> {
    let (Some(ui), Some(card)) = (s.models.card.as_ref(), s.models.card_page()) else { return Vec::new() };
    let mut order: Vec<usize> = (0..card.projects.len()).collect();
    if ui.sort == ProjectSort::Recent {
        order.sort_by(|&a, &b| card.projects[b].last_ts.cmp(&card.projects[a].last_ts));
    }
    order
}

/// A folder's last part, as projects are named everywhere else.
fn project_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(path)
}

const PROJECT_COLS: [f32; 5] = [40.0, 16.0, 14.0, 14.0, 16.0];

fn project_row(s: &State, i: usize) -> El {
    let order = project_order(s);
    let Some(card) = s.models.card_page() else { return el() };
    let Some(p) = order.get(i).and_then(|&k| card.projects.get(k)) else { return el() };
    // As the Projects page colours it over the same range, with any pin
    // picked a moment ago.
    let colors = theme::ProjectColors::new(card.project_pins.iter().map(String::as_str));
    let pin = s.projects.pin_of(&p.project, p.paint.pin.as_deref());
    let color = colors.color(&p.project, pin, p.paint.slot);
    let now = jiff::Timestamp::now().as_millisecond();
    let project = p.project.clone();
    row()
        .w_full()
        .h(PROJECT_ROW)
        .grid_columns(&PROJECT_COLS.map(|w| GridTrack::new(0.0, w)))
        .items_center()
        .radius(12.0)
        .hover_fill(Color::WHITE.alpha(0.04))
        .cursor(Cursor::Pointer)
        .role("button")
        .on_press(move |s: &mut State| s.open_project(project.clone()))
        .label(p.project.clone())
        .child(
            row()
                .px(10.0)
                .items_center()
                .gap(9.0)
                .min_w(0.0)
                .child(el().size(7.0, 7.0).radius(3.5).fill(color).drop_shadow(0.0, 0.0, 8.0, color))
                .child(
                    text(if p.project == "unknown" { "unknown".to_string() } else { project_name(&p.project).to_string() })
                        .font(theme::CAPTION)
                        .color(theme::text())
                        .truncate(),
                ),
        )
        .child(td(format::tokens(p.tokens), true))
        .child(td(format::grouped(p.calls), false))
        .child(td(format::cost(p.cost_usd), false))
        .child(td(p.last_ts.map(|t| format::day_ago(t, now)).unwrap_or_else(|| "—".into()), false))
}

fn projects(s: &State, ui: &CardUi, card: &ModelCard) -> El {
    let order = project_order(s);
    let count = card.projects.len().to_string();
    let sorts = row().gap(8.0).children([(ProjectSort::Tokens, "by tokens"), (ProjectSort::Recent, "by recent")].map(|(sort, label)| {
        nav_word(format!("card/sort/{label}"), label, ui.sort == sort, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            if let Some(card) = s.models.card.as_mut() {
                card.sort = sort;
            }
        })
    }));
    // Tells the list its keys are unchanged while nothing that orders it moved.
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&card.model, card.range.label(), ui.sort == ProjectSort::Recent, card.projects.len()).hash(&mut h);
    let version = h.finish();
    let rows = col()
        .key("rows")
        .w_full()
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            order.len(),
            PROJECT_ROW,
            |s: &State, i| {
                let order = project_order(s);
                match (s.models.card_page(), order.get(i)) {
                    (Some(card), Some(&k)) => Cow::Owned(format!("p/{}", card.projects[k].project)),
                    _ => Cow::Owned(format!("p/{i}")),
                }
            },
            project_row,
        )
        .virtual_rows_version(version);
    let list = col()
        .key(format!("card/projects/list/{}", card.model))
        .w_full()
        .h(300.0 - 28.0)
        .scroll(rune::ScrollSpec::default())
        .mask_linear(std::f32::consts::PI, [(0.0, 1.0), (0.82, 1.0), (1.0, 0.0)])
        .child(rows);
    col()
        .key("card/projects/box")
        .w_full()
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .mb(14.0)
                .child(row().gap(8.0).child(heading("projects")).child(text(count).font(theme::MONO_SM).color(theme::figure())))
                .child(sorts),
        )
        .child(
            row()
                .w_full()
                .grid_columns(&PROJECT_COLS.map(|w| GridTrack::new(0.0, w)))
                .child(th("project", Align::Start))
                .child(th("tokens", Align::End))
                .child(th("calls", Align::End))
                .child(th("est. cost", Align::End))
                .child(th("last used", Align::End)),
        )
        .child(list)
}

fn achievements(card: &ModelCard) -> El {
    let now = jiff::Timestamp::now().as_millisecond();
    if card.achievements.is_empty() {
        return el().key("card/achievements").h(56.0);
    }
    col()
        .key("card/achievements")
        .w_full()
        .px(GUTTER)
        .pt(46.0)
        .pb(56.0)
        .child(heading("achievements").mb(20.0))
        .child(row().w_full().gaps(24.0, 8.0).flex_wrap().children(card.achievements.iter().map(|a| {
            let when = match a.earned_ts {
                Some(t) => format!("earned {}", format::day_or_month(t, now)),
                None => "current standing".into(),
            };
            col()
                .key(format!("card/ach/{}/{}", a.kind, a.tier.as_deref().unwrap_or("")))
                .w(120.0)
                .items_center()
                .child(glyphs::medallion(&a.kind, a.tier.as_deref()))
                .child(text(a.title.to_lowercase()).font(theme::CAPTION).color(theme::bright()).mt(6.0).align(Align::Center))
                .child(text(a.value.to_lowercase()).font(theme::LABEL).color(theme::soft()).mt(5.0).align(Align::Center))
                .child(text(when).font(theme::MONO_XS).color(theme::axis()).mt(5.0).align(Align::Center))
        })))
}
