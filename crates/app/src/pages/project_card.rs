//! A project's card: where it lives and what it is built with, its headline
//! numbers and record for the range, its days with each day's models, then
//! the models and harnesses it ran on and every session.

use std::borrow::Cow;
use std::hash::{Hash, Hasher};

use rune::{Align, Color, Cursor, Cx, El, GridTrack, col, el, row, text, text_input};
use tt_core::pages::project_card::ProjectCard;

use crate::format;
use crate::pages::model_card::{heading, td, th};
use crate::pages::models::range_text;
use crate::pages::overview::waiting;
use crate::pages::projects::{color_dot, display_path, swatches};
use crate::shell::{dot, figure, nav_word, rise};
use crate::state::{MODEL_RANGES, Page, ProjectCardUi, SessionSort, State};
use crate::theme::{self, GUTTER, ProjectColors};
use crate::aurora::Palette;
use crate::widgets::daily_bars::{self, Layers, Series};
use crate::widgets::glyphs::{self, Fact};
use crate::widgets::marks::{self, Tints};

const SESSION_ROW: f32 = 38.0;
const SESSIONS_H: f32 = 330.0;
/// Tags offered while editing, after the ones already in use.
const STACK_PRESETS: [&str; 30] = [
    "tauri", "electron", "sveltekit", "svelte", "react", "next.js", "vue", "astro", "solid", "typescript", "javascript", "rust",
    "python", "go", "swift", "kotlin", "c++", "c", "c#", "zig", "java", "node.js", "bun", "tailwind", "flutter", "fastapi",
    "django", "sqlite", "postgresql", "docker",
];
const SUGGESTIONS: usize = 7;

/// The project's colour as the list shows it, with a pin picked a moment
/// ago; a project in the list's shared band takes TT1's stone here, where
/// its own chart needs a colour that reads.
fn colors(s: &State, card: &ProjectCard) -> (Color, bool) {
    let pin = s.projects.pin_of(&card.project, card.paint.pin.as_deref());
    let colors = ProjectColors::new(card.pins.iter().map(String::as_str).chain(pin));
    let c = if colors.named(&card.project, pin, card.paint.slot) {
        colors.color(&card.project, pin, card.paint.slot)
    } else {
        Color::srgb(0x8a8578)
    };
    (c, pin.is_some())
}

/// The colour behind the card.
pub fn palette(s: &State) -> Option<Palette> {
    let card = s.projects.card_page()?;
    Some(Palette::one(colors(s, card).0))
}

/// The figures that count when the card opens or its range moves, by key.
pub fn figures(card: &ProjectCard) -> Vec<(String, f64)> {
    vec![
        ("pcard/tokens".to_string(), card.tokens as f64),
        ("pcard/stat/cost".to_string(), card.cost_usd.unwrap_or(0.0)),
        ("pcard/stat/sessions".to_string(), card.sessions as f64),
        ("pcard/stat/avg".to_string(), avg_per_day(card) as f64),
        ("pcard/stat/share".to_string(), card.share * 100.0),
    ]
}

fn avg_per_day(card: &ProjectCard) -> i64 {
    if card.active_days > 0 { card.tokens / card.active_days } else { 0 }
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let Some(ui) = s.projects.card.as_ref() else { return waiting(s) };
    let Some(card) = s.projects.card_page() else {
        if s.projects.card_missing() {
            return missing(&ui.project);
        }
        return waiting(s);
    };
    let (color, pinned) = colors(s, card);
    let text_color = color.mix(Color::WHITE, if color.luminance() < 0.15 { 0.4 } else { 0.15 });
    let tints = Tints::new(card.models.iter().map(|m| m.model.as_str()));
    col()
        .key("pcard")
        .w_full()
        .child(rise(head(s, ui, card, color, pinned), 0))
        .child(rise(numbers(s, ui, card, color), 1))
        .child(rise(facts(card, color), 2))
        .child(rise(daily(ui, card, color, text_color, &tints), 3))
        .child(rise(
            row()
                .key("pcard/lower")
                .w_full()
                .px(GUTTER)
                .pt(46.0)
                // Wide enough that the two share bars never read as one.
                .gap(112.0)
                .items_start()
                .child(col().key("pcard/models").grow(1.5).min_w(0.0).child(models(card, &tints)))
                .child(col().key("pcard/harnesses").grow(1.0).min_w(0.0).child(harnesses(card))),
            4,
        ))
        .child(rise(sessions(s, ui, card, &tints), 5))
}

fn missing(project: &str) -> El {
    col()
        .key("pcard/missing")
        .px(GUTTER)
        .pt(40.0)
        .gap(14.0)
        .child(back())
        .child(text(display_path(project)).font(theme::CARD_TITLE).color(theme::bright()))
        .child(text("nothing recorded for this project").font(theme::CAPTION).color(theme::dim()))
}

fn back() -> El {
    text("← all projects")
        .key("pcard/back")
        .font(theme::CAPTION)
        .color(theme::dim())
        .hover_brightness(1.5)
        .cursor(Cursor::Pointer)
        .role("link")
        .on_press(|s: &mut State, tx: &mut rune::Tx| s.back_to_list(Page::Projects, tx))
}

/// A small text action ("reveal in files", "copy path", "edit").
fn action(key: String, label: &str) -> El {
    text(label.to_string()).key(key).font(theme::CAPTION).color(theme::figure()).hover_brightness(1.6).cursor(Cursor::Pointer).role("button")
}

fn card_ui(s: &mut State) -> Option<&mut ProjectCardUi> {
    s.projects.card.as_mut()
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn head(s: &State, ui: &ProjectCardUi, card: &ProjectCard, color: Color, pinned: bool) -> El {
    let unknown = card.project == "unknown";
    let since = card.first_ts.map(|t| format!(" · since {}", format::moment(t).split(',').next().unwrap_or_default())).unwrap_or_default();
    let sub = format!(
        "{} calls across {} · {} · {}{since}",
        format::grouped(card.calls),
        plural(card.sessions as usize, "session", "sessions"),
        plural(card.harnesses.len(), "harness", "harnesses"),
        plural(card.models.len(), "model", "models"),
    );
    let ranges = row().gap(10.0).children(MODEL_RANGES.map(|r| {
        nav_word(format!("pcard/range/{}", r.label()), r.label(), ui.range == r, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            s.set_project_card_range(r);
        })
    }));

    let mut title = row().items_center().gap(16.0).mt(14.0);
    if !unknown {
        title = title.child(color_dot("pcard/dot".into(), 14.0, color, pinned, |s: &mut State| {
            if let Some(card) = card_ui(s) {
                card.picking = !card.picking;
            }
        }));
    }
    title = title.child(
        text(if unknown { "unknown project".to_string() } else { card.name.clone() })
            .font(theme::CARD_TITLE)
            .color(theme::bright())
            .text_shadow(0.0, 0.0, 36.0, color)
            .truncate(),
    );

    let mut left = col().min_w(0.0).shrink().child(back()).child(title);
    if ui.picking && !unknown {
        left = left.child(swatches("pcard", &card.project, 9.0, |s| {
            if let Some(card) = card_ui(s) {
                card.picking = false;
            }
        })
        .mt(14.0)
        .ml(30.0));
    }
    left = left.child(text(sub).font(theme::BODY).color(theme::soft()).mt(14.0));
    if unknown {
        left = left.child(text("calls with no detected folder, or from a folder you've ignored").font(theme::CAPTION).color(theme::axis()).mt(12.0));
    } else {
        left = left.child(where_it_lives(ui, card)).child(stack(s, ui, card));
        if !card.also.is_empty() {
            const SHOWN: usize = 3;
            let mut also = row()
                .key("pcard/also")
                .items_end()
                .gaps(6.0, 14.0)
                .flex_wrap()
                .mt(12.0)
                .child(text("also counts").font(theme::LABEL).color(theme::axis()))
                .children(card.also.iter().take(SHOWN).map(|f| text(display_path(f)).font(theme::MONO_SM).color(theme::figure())));
            if card.also.len() > SHOWN {
                also = also.child(text(format!("+{} more", card.also.len() - SHOWN)).font(theme::LABEL).color(theme::axis()));
            }
            left = left.child(also);
        }
    }
    row()
        .key("pcard/head")
        .w_full()
        .px(GUTTER)
        .pt(30.0)
        .items_end()
        .justify_between()
        .gap(40.0)
        .child(left)
        .child(ranges.pb(2.0))
}

/// The folder, with "reveal in files" (while it exists) and "copy path".
fn where_it_lives(ui: &ProjectCardUi, card: &ProjectCard) -> El {
    let mut line = row()
        .key("pcard/path")
        .items_end()
        .gaps(8.0, 22.0)
        .flex_wrap()
        .mt(16.0)
        .child(text(display_path(&card.project)).font(theme::MONO).color(theme::soft()));
    if card.exists {
        let path = card.project.clone();
        line = line.child(action("pcard/reveal".into(), "reveal in files").on_press(move |_: &mut State, tx: &mut rune::Tx| {
            if let Err(e) = tx.reveal_path(&path) {
                eprintln!("tokentrail: reveal {path}: {e:?}");
            }
        }));
    }
    let path = card.project.clone();
    let copied = ui.copied.as_deref() == Some(card.project.as_str());
    line.child(action("pcard/copy".into(), if copied { "copied" } else { "copy path" }).on_press(move |s: &mut State, tx: &mut rune::Tx| {
        tx.copy(path.clone());
        if let Some(card) = card_ui(s) {
            card.copied = Some(path.clone());
        }
    }))
}

/// The stack tags. "edit" gives each a × and offers tags in use elsewhere
/// (then TT1's presets) and a field for any other.
fn stack(s: &State, ui: &ProjectCardUi, card: &ProjectCard) -> El {
    let tags: Vec<String> = s.projects.stack_of(&card.project, &card.stack).to_vec();
    let mut line = row()
        .key("pcard/stack")
        .items_center()
        .gaps(8.0, 16.0)
        .flex_wrap()
        .mt(12.0)
        .child(text("stack").font(theme::LABEL).color(theme::axis()));
    for t in &tags {
        let mut tag = row().key(format!("pcard/tag/{t}")).items_center().child(text(t.clone()).font(theme::CAPTION).color(theme::text()));
        if ui.editing {
            let (project, keep, gone) = (card.project.clone(), tags.clone(), t.clone());
            tag = tag
                .child(text("×").font(theme::CAPTION).color(Color::srgb(0xff8fa8)).ml(4.0))
                .cursor(Cursor::Pointer)
                .role("button")
                .label(format!("remove {t}"))
                .hover_brightness(1.4)
                .on_press(move |s: &mut State| {
                    s.set_project_stack(&project, keep.iter().filter(|x| **x != gone).cloned().collect());
                });
        }
        line = line.child(tag);
    }
    if tags.is_empty() && !ui.editing {
        line = line.child(text("none yet").font(theme::CAPTION).color(theme::axis()));
    }
    if ui.editing {
        let used = |t: &str| tags.iter().any(|x| x.eq_ignore_ascii_case(t));
        let known = card.known_tags.iter().map(|(t, _)| t.as_str());
        let mut offered: Vec<&str> = Vec::new();
        for t in known.chain(STACK_PRESETS) {
            if !used(t) && !offered.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                offered.push(t);
            }
            if offered.len() == SUGGESTIONS {
                break;
            }
        }
        for t in offered {
            let (project, mut next) = (card.project.clone(), tags.clone());
            next.push(t.to_string());
            line = line.child(
                text(format!("+ {t}"))
                    .key(format!("pcard/suggest/{t}"))
                    .font(theme::CAPTION)
                    .color(theme::axis())
                    .hover_brightness(1.8)
                    .cursor(Cursor::Pointer)
                    .role("button")
                    .on_press(move |s: &mut State| s.set_project_stack(&project, next.clone())),
            );
        }
        line = line.child(tag_field(&s.projects.tag, card.project.clone(), tags.clone()));
    }
    let label = if ui.editing { "done" } else { "edit" };
    line.child(action("pcard/edit".into(), label).font(theme::LABEL).on_press(|s: &mut State| {
        if let Some(card) = card_ui(s) {
            card.editing = !card.editing;
        }
        s.projects.tag = rune::TextEdit::default();
    }))
}

/// A small field that adds whatever is typed as a tag on Return.
fn tag_field(edit: &rune::TextEdit, project: String, tags: Vec<String>) -> El {
    row()
        .key("pcard/tag-field/box")
        .w(120.0)
        .h(26.0)
        .px(10.0)
        .radius(13.0)
        .items_center()
        .fill(Color::WHITE.alpha(if edit.focused { 0.08 } else { 0.05 }))
        .child(
            text_input(edit, theme::LABEL)
                .key("pcard/tag-field")
                .label("add a tag")
                .color(theme::text())
                .placeholder("add a tag", theme::axis())
                .single_line()
                .caret_blink(false)
                .w_full()
                .on_edit(|s: &mut State| &mut s.projects.tag)
                .on_submit(move |s: &mut State, _tx: &mut rune::Tx| {
                    let typed = s.projects.tag.text.trim().to_string();
                    if typed.is_empty() || tags.iter().any(|t| t.eq_ignore_ascii_case(&typed)) {
                        return;
                    }
                    let mut next = tags.clone();
                    next.push(typed);
                    s.set_project_stack(&project, next);
                    s.projects.tag = rune::TextEdit::default();
                }),
        )
}

fn numbers(s: &State, ui: &ProjectCardUi, card: &ProjectCard, color: Color) -> El {
    let (num, unit) = format::tokens_split(s.counted("pcard/tokens", card.tokens as f64).round() as i64);
    let avg = avg_per_day(card);
    let per_m = match card.cost_usd {
        Some(c) if card.tokens > 0 => format!("{} per million", format::cost(Some(c / card.tokens as f64 * 1e6))),
        _ => "not priced".into(),
    };
    let each = if card.sessions > 0 { card.calls as f64 / card.sessions as f64 } else { 0.0 };
    let stat = |key: &str, v: f64, show: &dyn Fn(f64) -> String, label: String| {
        let shown = show(s.counted(&format!("pcard/stat/{key}"), v));
        col()
            .key(format!("pcard/stat/{key}"))
            .child(figure(format!("pcard/stat/{key}/value"), shown, show(v), theme::CARD_STAT, theme::bright()))
            .child(text(label).font(theme::LABEL).color(theme::dim()).mt(9.0))
    };
    row()
        .key("pcard/numbers")
        .w_full()
        .px(GUTTER)
        .pt(38.0)
        .items_end()
        .justify_between()
        .gap(40.0)
        .child(
            col()
                .key("pcard/tokens")
                .child(
                    row()
                        .items_end()
                        .child(figure("pcard/tokens/value", num, format::tokens_split(card.tokens).0, theme::CARD_HERO, theme::bright()))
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
            "sessions",
            card.sessions as f64,
            &|v| format::grouped(v.round() as i64),
            format!("sessions · {each:.1} calls each"),
        ))
        .child(stat("avg", avg as f64, &|v| format::tokens(v.round() as i64), format!("a day · {} active days", card.active_days)))
        .child(
            row()
                .key("pcard/share")
                .items_center()
                .gap(12.0)
                .child(glyphs::share_ring(card.share, color))
                .child(stat("share", card.share * 100.0, &|v| format!("{v:.1}%"), "of all project tokens".into())),
        )
}

fn facts(card: &ProjectCard, color: Color) -> El {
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
        ("last", Fact::LastUsed, "last active", card.last_ts.map(|t| format::ago(t, now)).unwrap_or_else(|| "—".into())),
        ("streak", Fact::Streak, "streak", streak),
        ("peak", Fact::PeakDay, "peak day", peak),
    ];
    row().key("pcard/facts").w_full().px(GUTTER).pt(32.0).justify_between().gap(32.0).children(items.into_iter().map(
        |(key, kind, label, value)| {
            row()
                .key(format!("pcard/fact/{key}"))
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

fn layer_switch(key: &str, label: &str, on: bool, swatch: Color, glow: Color, pick: fn(&mut ProjectCardUi)) -> El {
    row()
        .key(format!("pcard/layer/{key}"))
        .items_start()
        .child(el().w(14.0).h(2.0).radius(2.0).fill(swatch).drop_shadow(0.0, 0.0, 6.0, glow).mt(11.0).mr(3.0))
        .child(nav_word(format!("pcard/layer/{key}/word"), label, on, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            if let Some(card) = card_ui(s) {
                pick(card);
            }
        }))
}

fn set_hover(s: &mut State, k: Option<usize>) {
    if let Some(card) = card_ui(s)
        && card.hover != k
    {
        card.hover = k;
    }
}

fn daily(ui: &ProjectCardUi, card: &ProjectCard, color: Color, text_color: Color, tints: &Tints) -> El {
    // A day's models, biggest first: three, then how many more.
    let detail = |i: usize| -> El {
        const SHOWN: usize = 3;
        let models = &card.day_models[i];
        let mut list = col().gap(5.0);
        for (m, v) in models.iter().take(SHOWN) {
            let c = tints.color(m);
            list = list.child(
                row()
                    .key(format!("daily/tip/model/{m}"))
                    .items_center()
                    .gap(8.0)
                    .child(theme::glow(dot(6.0, c), c, 6.0))
                    .child(text(m.clone()).font(theme::LABEL).color(theme::soft()).grow(1.0).min_w(0.0).truncate())
                    .child(text(format::tokens(*v)).font(theme::MONO_SM).color(theme::text()).ml(12.0)),
            );
        }
        if models.len() > SHOWN {
            let more = models.len() - SHOWN;
            list = list.child(text(format!("+{more} more")).font(theme::LABEL).color(theme::axis()).pl(14.0));
        }
        list
    };
    col()
        .key("pcard/daily")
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
        .child(if card.columns().is_empty() {
            let last = card.last_ts.map(|t| format::day_ago(t, jiff::Timestamp::now().as_millisecond())).unwrap_or_else(|| "—".into());
            col()
                .key("daily")
                .w_full()
                .h(250.0)
                .mt(26.0)
                .center()
                .child(text(format!("no usage in this window · last active {last}")).font(theme::CAPTION).color(theme::axis()))
        } else {
            daily_bars::view(
                &Series {
                    days: &card.days,
                    unit: daily_bars::Unit::Tokens,
                    columns: card.columns(),
                    peak: card.peak,
                    range: card.range,
                    set_hover,
                    detail: Some(&detail),
                },
                color,
                text_color,
                Layers { running_total: ui.running_total, rolling: ui.rolling },
                ui.hover,
            )
        })
}

/// A joined bar of shares, each part in its colour, with a gap between.
fn share_bar(key: &str, parts: Vec<(String, f32, El, Color)>) -> El {
    row().key(format!("{key}/bar")).w_full().h(6.0).gap(3.0).mb(16.0).children(parts.into_iter().map(|(k, share, fill, glow)| {
        fill.key(format!("{key}/bar/{k}")).h(6.0).radius(3.0).w_frac((share - 0.004).max(0.004)).drop_shadow(0.0, 0.0, 12.0, glow.alpha(0.7))
    }))
}

fn models(card: &ProjectCard, tints: &Tints) -> El {
    let total = card.tokens.max(1) as f32;
    let now = jiff::Timestamp::now().as_millisecond();
    // Each column keeps the room its figures need, so dates never run together.
    let cols = [(150.0, 2.6), (44.0, 0.9), (56.0, 1.1), (60.0, 1.3), (68.0, 1.2), (60.0, 1.1), (78.0, 1.2)]
        .map(|(min, share)| GridTrack::new(min, share));
    let bar = share_bar(
        "pcard/models",
        card.models
            .iter()
            .map(|m| {
                let (family, rank) = tints.of(&m.model);
                (m.model.clone(), m.tokens as f32 / total, marks::family_fill(el(), family, rank), theme::family_color(family, rank))
            })
            .collect(),
    );
    let mut table = col().key("pcard/models/table").w_full().child(
        row()
            .grid_columns(&cols)
            .child(th("model", Align::Start))
            .child(th("share", Align::End))
            .child(th("calls", Align::End))
            .child(th("tokens", Align::End))
            .child(th("est. cost", Align::End))
            .child(th("first", Align::End))
            .child(th("last", Align::End)),
    );
    for m in &card.models {
        let model = m.model.clone();
        table = table.child(
            row()
                .key(format!("pcard/model/{}", m.model))
                .grid_columns(&cols)
                .items_center()
                .radius(12.0)
                .hover_fill(Color::WHITE.alpha(0.04))
                .cursor(Cursor::Pointer)
                .role("button")
                .label(m.model.clone())
                .on_press(move |s: &mut State| s.open_card(model.clone()))
                .child(row().px(10.0).py(7.0).min_w(0.0).clip_fade_x_edges(0.0, 12.0).child(marks::model_capsule(&m.model, tints)))
                .child(td(format::share(m.tokens as f64 / total as f64), false))
                .child(td(format::grouped(m.calls), false))
                .child(td(format::tokens(m.tokens), true))
                .child(td(format::cost(m.cost_usd), false))
                .child(td(m.first_ts.map(|t| format::day_or_month(t, now)).unwrap_or_else(|| "—".into()), false))
                .child(td(m.last_ts.map(|t| format::day_ago(t, now)).unwrap_or_else(|| "—".into()), false)),
        );
    }
    col()
        .key("pcard/models/box")
        .w_full()
        .child(row().gap(8.0).mb(14.0).child(heading("models")).child(text(card.models.len().to_string()).font(theme::MONO_SM).color(theme::figure())))
        .child(bar)
        .child(table)
}

fn harnesses(card: &ProjectCard) -> El {
    let total = card.tokens.max(1) as f32;
    let cols = [38.0, 17.0, 15.0, 15.0, 15.0].map(|w| GridTrack::new(0.0, w));
    let bar = share_bar(
        "pcard/harnesses",
        card.harnesses
            .iter()
            .map(|h| {
                let color = theme::source_color(&h.source);
                let fill = if h.source == "antigravity" {
                    let [a, b, c] = theme::gemini_stops();
                    el().linear_gradient(std::f32::consts::PI / 2.0, [(0.0, a), (0.5, b), (1.0, c)])
                } else {
                    el().fill(color)
                };
                (h.source.clone(), h.tokens as f32 / total, fill, color)
            })
            .collect(),
    );
    let mut table = col().key("pcard/harnesses/table").w_full().child(
        row()
            .grid_columns(&cols)
            .child(th("harness", Align::Start))
            .child(th("tokens", Align::End))
            .child(th("calls", Align::End))
            .child(th("sessions", Align::End))
            .child(th("est. cost", Align::End)),
    );
    for h in &card.harnesses {
        table = table.child(
            row()
                .key(format!("pcard/harness/{}", h.source))
                .grid_columns(&cols)
                .items_center()
                .radius(12.0)
                .hover_fill(Color::WHITE.alpha(0.04))
                .child(row().px(10.0).py(7.0).child(marks::capsule(&h.source, None)))
                .child(td(format::tokens(h.tokens), true))
                .child(td(format::grouped(h.calls), false))
                .child(td(format::grouped(h.sessions), false))
                .child(td(format::cost(h.cost_usd), false)),
        );
    }
    col()
        .key("pcard/harnesses/box")
        .w_full()
        .child(row().gap(8.0).mb(14.0).child(heading("harnesses")).child(text(card.harnesses.len().to_string()).font(theme::MONO_SM).color(theme::figure())))
        .child(bar)
        .child(table)
}

/// The sessions in view order: as stored (most recent first), or biggest.
fn session_order(s: &State) -> Vec<usize> {
    let (Some(ui), Some(card)) = (s.projects.card.as_ref(), s.projects.card_page()) else { return Vec::new() };
    let mut order: Vec<usize> = (0..card.session_list.len()).collect();
    if ui.sessions == SessionSort::Biggest {
        order.sort_by_key(|&i| std::cmp::Reverse(card.session_list[i].tokens));
    }
    order
}

const SESSION_COLS: [f32; 8] = [17.0, 15.0, 21.0, 8.0, 10.0, 9.0, 12.0, 8.0];

/// "1h 05m", "12m", "<1m".
fn length(ms: i64) -> String {
    let mins = ms / 60_000;
    match mins {
        0 => "<1m".into(),
        1..=59 => format!("{mins}m"),
        _ => format!("{}h {:02}m", mins / 60, mins % 60),
    }
}

/// A session id short enough for its column: its first eight characters.
fn short_id(id: &str) -> String {
    if id.chars().count() > 9 { format!("{}…", id.chars().take(8).collect::<String>()) } else { id.to_string() }
}

fn session_row(s: &State, i: usize) -> El {
    let order = session_order(s);
    let (Some(ui), Some(card)) = (s.projects.card.as_ref(), s.projects.card_page()) else { return el() };
    let Some(x) = order.get(i).and_then(|&k| card.session_list.get(k)) else { return el() };
    let tints = Tints::new(card.models.iter().map(|m| m.model.as_str()));
    let now = jiff::Timestamp::now().as_millisecond();
    let copied = ui.copied.as_deref() == Some(x.id.as_str());
    let id = x.id.clone();
    row()
        .w_full()
        .h(SESSION_ROW)
        .grid_columns(&SESSION_COLS.map(|w| GridTrack::new(0.0, w)))
        .items_center()
        .radius(12.0)
        .hover_fill(Color::WHITE.alpha(0.04))
        .hover_group()
        .child(
            row()
                .px(10.0)
                .items_center()
                .gap(8.0)
                .min_w(0.0)
                .child(text(short_id(&x.id)).font(theme::MONO_SM).color(theme::soft()))
                .child(
                    text(if copied { "copied" } else { "copy" })
                        .font(theme::MONO_XXS)
                        .color(theme::axis())
                        .group_color(theme::text())
                        .cursor(Cursor::Pointer)
                        .role("button")
                        .label("copy session id")
                        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                            tx.copy(id.clone());
                            if let Some(card) = card_ui(s) {
                                card.copied = Some(id.clone());
                            }
                        }),
                ),
        )
        .child(row().px(10.0).min_w(0.0).child(marks::capsule(&x.source, None)))
        .child(row().px(10.0).gap(12.0).min_w(0.0).clip_fade_x_edges(0.0, 14.0).children(x.models.iter().map(|m| {
            let c = tints.color(m);
            row().items_center().gap(6.0).shrink_by(0.0).child(dot(6.0, c)).child(text(m.clone()).font(theme::LABEL).color(theme::soft()))
        })))
        .child(td(format::grouped(x.calls), false))
        .child(td(format::tokens(x.tokens), true))
        .child(td(format::cost(x.cost_usd), false))
        .child(td(format!("{} {}", format::day_ago(x.first_ts, now), format::clock(x.first_ts)), false))
        .child(td(length(x.last_ts - x.first_ts), false))
}

fn sessions(s: &State, ui: &ProjectCardUi, card: &ProjectCard, _tints: &Tints) -> El {
    let order = session_order(s);
    let sorts = row().gap(8.0).children([(SessionSort::Recent, "recent"), (SessionSort::Biggest, "biggest")].map(|(sort, label)| {
        nav_word(format!("pcard/sessions/{label}"), label, ui.sessions == sort, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            if let Some(card) = card_ui(s) {
                card.sessions = sort;
            }
        })
    }));
    // Tells the list its keys are unchanged while nothing that orders it moved.
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&card.project, card.range.label(), ui.sessions == SessionSort::Biggest, card.session_list.len()).hash(&mut h);
    let rows = col()
        .key("rows")
        .w_full()
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            order.len(),
            SESSION_ROW,
            |s: &State, i| {
                let order = session_order(s);
                match (s.projects.card_page(), order.get(i)) {
                    (Some(card), Some(&k)) => Cow::Owned(format!("s/{}/{}", card.session_list[k].source, card.session_list[k].id)),
                    _ => Cow::Owned(format!("s/{i}")),
                }
            },
            session_row,
        )
        .virtual_rows_version(h.finish());
    let list = col()
        .key(format!("pcard/sessions/list/{}", card.project))
        .w_full()
        .h(SESSIONS_H)
        .scroll(rune::ScrollSpec::default())
        .mask_linear(std::f32::consts::PI, [(0.0, 1.0), (0.84, 1.0), (1.0, 0.0)])
        .child(rows);
    col()
        .key("pcard/sessions")
        .w_full()
        .px(GUTTER)
        .pt(46.0)
        .pb(56.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .mb(14.0)
                .child(row().gap(8.0).child(heading("sessions")).child(text(format::grouped(card.sessions)).font(theme::MONO_SM).color(theme::figure())))
                .child(sorts),
        )
        .child(
            row()
                .w_full()
                .grid_columns(&SESSION_COLS.map(|w| GridTrack::new(0.0, w)))
                .child(th("session", Align::Start))
                .child(th("harness", Align::Start))
                .child(th("models", Align::Start))
                .child(th("calls", Align::End))
                .child(th("tokens", Align::End))
                .child(th("est. cost", Align::End))
                .child(th("started", Align::End))
                .child(th("length", Align::End)),
        )
        .child(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_and_ids_read_short() {
        assert_eq!(length(30_000), "<1m");
        assert_eq!(length(12 * 60_000), "12m");
        assert_eq!(length(65 * 60_000), "1h 05m");
        assert_eq!(short_id("5f3a0b12-aaaa-4bbb"), "5f3a0b12…");
        assert_eq!(short_id("abc"), "abc");
    }
}
