//! A family's card: its range numbers and record, the gradient daily chart
//! with handovers, the line of models, harnesses, projects and achievements.

use std::borrow::Cow;
use std::hash::{Hash, Hasher};

use rune::{Align, Color, Cursor, Cx, El, GridTrack, TextEdit, Tx, col, el, row, text, text_input};
use tt_core::pages::family::Handover;
use tt_core::pages::family_card::FamilyCard;

use crate::format;
use crate::pages::models::range_text;
use crate::pages::overview::waiting;
use crate::shell::{figure, nav_word, rise};
use crate::state::{FamilyCardUi, FamilyProjectSort, HandoverEditMode, MODEL_RANGES, State};
use crate::theme::{self, GUTTER};
use crate::widgets::family_chart::{self, Layers};
use crate::widgets::glyphs::{self, Fact};
use crate::widgets::marks;

const PROJECT_ROW: f32 = 36.0;

pub fn figures(card: &FamilyCard) -> Vec<(String, f64)> {
    vec![
        ("family-card/tokens".into(), card.tokens as f64),
        ("family-card/stat/cost".into(), card.cost_usd.unwrap_or(0.0)),
        ("family-card/stat/calls".into(), card.calls as f64),
        ("family-card/stat/avg".into(), avg_per_day(card) as f64),
        ("family-card/stat/share".into(), card.share * 100.0),
    ]
}

fn avg_per_day(card: &FamilyCard) -> i64 {
    if card.active_days > 0 {
        card.tokens / card.active_days
    } else {
        0
    }
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let Some(ui) = s.families.card.as_ref() else {
        return waiting(s);
    };
    let Some(card) = s.families.card_page() else {
        if s.families.card_missing() {
            return missing(&ui.family);
        }
        return waiting(s);
    };
    let color = theme::family_color(&card.family, card.color_rank);
    let text_color = theme::family_text(&card.family, card.color_rank);
    col()
        .key("family-card")
        .w_full()
        .child(rise(head(ui, card, color), 0))
        .child(rise(numbers(s, ui, card, color), 1))
        .child(rise(facts(s, card, color), 2))
        .child(rise(daily(ui, card, color, text_color), 3))
        .child(rise(line_of_models(s, card, color, text_color), 4))
        .child(rise(
            row()
                .key("family-card/lower")
                .w_full()
                .px(GUTTER)
                .pt(46.0)
                .gap(64.0)
                .items_start()
                .child(
                    col()
                        .key("family-card/harnesses")
                        .grow(1.0)
                        .min_w(0.0)
                        .child(harnesses(card)),
                )
                .child(
                    col()
                        .key("family-card/projects")
                        .grow(1.6)
                        .min_w(0.0)
                        .child(projects(s, ui, card)),
                ),
            5,
        ))
        .child(rise(achievements(card), 6))
}

fn missing(family: &str) -> El {
    col()
        .key("family-card/missing")
        .px(GUTTER)
        .pt(40.0)
        .gap(14.0)
        .child(back())
        .child(
            text(family.to_string())
                .font(theme::CARD_TITLE)
                .color(theme::bright()),
        )
        .child(
            text("nothing recorded for this family")
                .font(theme::CAPTION)
                .color(theme::dim()),
        )
}

fn back() -> El {
    text("← all families")
        .key("family-card/back")
        .font(theme::CAPTION)
        .color(theme::dim())
        .hover_brightness(1.5)
        .cursor(Cursor::Pointer)
        .role("link")
        .on_press(|s: &mut State, tx: &mut rune::Tx| {
            s.back_to_list(crate::state::Page::Families, tx)
        })
}

fn head(ui: &FamilyCardUi, card: &FamilyCard, color: Color) -> El {
    let ranges = row().gap(10.0).children(MODEL_RANGES.map(|r| {
        nav_word(
            format!("family-card/range/{}", r.label()),
            r.label(),
            ui.range == r,
            theme::NAV_SM,
            move |s: &mut State, _: &mut rune::Tx| {
                s.set_family_card_range(r);
            },
        )
    }));
    let count = card.harnesses.len();
    let since = card
        .first_ts
        .map(|t| {
            format!(
                " · since {}",
                format::moment(t).split(',').next().unwrap_or_default()
            )
        })
        .unwrap_or_default();
    let sub = format!(
        "{} models · {} calls across {} harness{} · {} sessions{}",
        card.models.len(),
        format::grouped(card.calls),
        count,
        if count == 1 { "" } else { "es" },
        format::grouped(card.sessions),
        since
    );
    row()
        .key("family-card/head")
        .w_full()
        .px(GUTTER)
        .pt(30.0)
        .items_end()
        .justify_between()
        .gap(32.0)
        .child(
            col()
                .min_w(0.0)
                .child(back())
                .child(
                    row()
                        .items_center()
                        .gap(18.0)
                        .mt(12.0)
                        .child(
                            marks::family_fill(el(), &card.family, card.color_rank)
                                .size(16.0, 16.0)
                                .radius(8.0)
                                .shadow(0.0, 18.0, color),
                        )
                        .child(
                            text(card.family.clone())
                                .font(theme::CARD_TITLE)
                                .color(theme::bright())
                                .text_shadow(0.0, 0.0, 36.0, color),
                        ),
                )
                .child(text(sub).font(theme::CAPTION).color(theme::dim()).mt(12.0)),
        )
        .child(ranges.pb(2.0))
}

fn stat(key: &str, s: &State, v: f64, show_v: &dyn Fn(f64) -> String, label: String) -> El {
    let id = format!("family-card/stat/{key}");
    let shown = show_v(s.counted(&id, v));
    col()
        .key(id.clone())
        .child(figure(
            format!("{id}/value"),
            shown,
            show_v(v),
            theme::CARD_STAT,
            theme::bright(),
        ))
        .child(text(label).font(theme::LABEL).color(theme::dim()).mt(9.0))
}

fn numbers(s: &State, ui: &FamilyCardUi, card: &FamilyCard, color: Color) -> El {
    let (num, unit) =
        format::tokens_split(s.counted("family-card/tokens", card.tokens as f64).round() as i64);
    let avg = avg_per_day(card);
    let per_m = match card.cost_usd {
        Some(c) if card.tokens > 0 => format!(
            "{} per million",
            format::cost(Some(c / card.tokens as f64 * 1e6))
        ),
        _ => "not priced".into(),
    };
    row()
        .key("family-card/numbers")
        .w_full()
        .px(GUTTER)
        .pt(38.0)
        .items_end()
        .justify_between()
        .gap(40.0)
        .child(
            col()
                .key("family-card/tokens")
                .child(
                    row()
                        .items_end()
                        .child(figure(
                            "family-card/tokens/value",
                            num,
                            format::tokens_split(card.tokens).0,
                            theme::CARD_HERO,
                            theme::bright(),
                        ))
                        .child(
                            text(unit)
                                .font(theme::CARD_UNIT)
                                .color(theme::soft())
                                .ml(6.0)
                                .mb(6.0),
                        ),
                )
                .child(
                    text(format!("tokens · {}", range_text(ui.range)))
                        .font(theme::LABEL)
                        .color(theme::dim())
                        .mt(10.0),
                ),
        )
        .child(stat(
            "cost",
            s,
            card.cost_usd.unwrap_or(0.0),
            &|v| format::cost(card.cost_usd.map(|_| v)),
            format!("est. cost · {per_m}"),
        ))
        .child(stat(
            "calls",
            s,
            card.calls as f64,
            &|v| format::grouped(v.round() as i64),
            format!("calls · {} sessions", format::grouped(card.sessions)),
        ))
        .child(stat(
            "avg",
            s,
            avg as f64,
            &|v| format::tokens(v.round() as i64),
            format!("a day · {} active days", card.active_days),
        ))
        .child(
            row()
                .key("family-card/share")
                .items_center()
                .gap(12.0)
                .child(glyphs::share_ring(card.share, color))
                .child(stat(
                    "share",
                    s,
                    card.share * 100.0,
                    &|v| format!("{v:.1}%"),
                    "of all your tokens".into(),
                )),
        )
}

fn facts(s: &State, card: &FamilyCard, color: Color) -> El {
    let _ = s;
    let now = jiff::Timestamp::now().as_millisecond();
    let streak = match (card.current_streak, card.longest_streak) {
        (0, best) => format!("{best}d best"),
        (cur, best) => format!("{cur}d now · {best}d best"),
    };
    let peak = match (card.peak_day.as_deref(), card.peak_day_tokens) {
        (Some(d), t) => format!("{} · {}", format::short_date(d), format::tokens(t)),
        _ => "—".into(),
    };
    let top = card
        .models
        .iter()
        .max_by_key(|m| (m.tokens, std::cmp::Reverse(m.model.clone())));
    let top_text = top
        .map(|m| {
            format!(
                "{} · {:.0}%",
                m.model,
                if card.tokens > 0 {
                    m.tokens as f64 / card.tokens as f64 * 100.0
                } else {
                    0.0
                }
            )
        })
        .unwrap_or_else(|| "—".into());
    let items = [
        (
            "first",
            Fact::FirstRecorded,
            "first recorded",
            card.first_ts
                .map(format::moment)
                .unwrap_or_else(|| "—".into()),
        ),
        (
            "last",
            Fact::LastUsed,
            "last used",
            card.last_ts
                .map(|t| format::ago(t, now))
                .unwrap_or_else(|| "—".into()),
        ),
        ("streak", Fact::Streak, "streak", streak),
        ("top", Fact::Big6(true), "top model", top_text),
        ("peak", Fact::PeakDay, "peak day", peak),
    ];
    row()
        .key("family-card/facts")
        .w_full()
        .px(GUTTER)
        .pt(32.0)
        .justify_between()
        .gap(32.0)
        .children(items.into_iter().map(|(key, kind, label, value)| {
            row()
                .key(format!("family-card/fact/{key}"))
                .items_center()
                .gap(10.0)
                .child(glyphs::fact(kind, color))
                .child(
                    col()
                        .child(text(label).font(theme::LABEL).color(theme::dim()))
                        .child(
                            text(value)
                                .font(theme::CAPTION)
                                .color(theme::text())
                                .mt(4.0),
                        ),
                )
        }))
}

fn layer_switch(
    key: &str,
    label: &str,
    on: bool,
    swatch: Color,
    glow: Color,
    pick: fn(&mut FamilyCardUi),
) -> El {
    row()
        .items_start()
        .child(
            el().w(14.0)
                .h(2.0)
                .radius(2.0)
                .fill(swatch)
                .shadow(0.0, 6.0, glow)
                .mt(11.0)
                .mr(3.0),
        )
        .child(nav_word(
            format!("family-card/layer/{key}"),
            label,
            on,
            theme::NAV_SM,
            move |s: &mut State, _: &mut rune::Tx| {
                if let Some(card) = s.families.card.as_mut() {
                    pick(card);
                }
            },
        ))
}

fn daily(ui: &FamilyCardUi, card: &FamilyCard, color: Color, text_color: Color) -> El {
    let layers = Layers {
        handovers: ui.handovers,
        running_total: ui.running_total,
        rolling: ui.rolling,
    };
    let (handovers, placing) = match ui.handover_edit.as_ref() {
        Some(edit) if edit.mode == HandoverEditMode::Manual => {
            (edit.rows.as_slice(), edit.pick.is_some())
        }
        _ => (card.handovers.as_slice(), false),
    };
    col()
        .key("family-card/daily")
        .w_full()
        .px(GUTTER)
        .pt(46.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    text("daily tokens")
                        .font(theme::CAPTION)
                        .color(theme::dim()),
                )
                .child(
                    row()
                        .gap(22.0)
                        .child(layer_switch(
                            "hand",
                            "handovers",
                            ui.handovers,
                            Color::WHITE,
                            color,
                            |c| c.handovers = !c.handovers,
                        ))
                        .child(layer_switch(
                            "cum",
                            "running total",
                            ui.running_total,
                            text_color,
                            color,
                            |c| c.running_total = !c.running_total,
                        ))
                        .child(layer_switch(
                            "roll",
                            "7-day average",
                            ui.rolling,
                            Color::WHITE,
                            Color::WHITE,
                            |c| c.rolling = !c.rolling,
                        ))
                        .child(handover_edit_link(ui, card)),
                ),
        )
        .child(family_chart::view(
            card, color, text_color, layers, ui.hover, handovers, placing,
        ))
        .child(handover_editor(ui, card, color, text_color))
}

fn handover_edit_link(ui: &FamilyCardUi, card: &FamilyCard) -> El {
    if card.is_other {
        return el();
    }
    let editing = ui.handover_edit.is_some();
    text(if editing { "cancel" } else { "edit" })
        .key("family-card/handovers/edit")
        .font(theme::LABEL)
        .color(theme::soft())
        .hover_brightness(1.4)
        .cursor(Cursor::Pointer)
        .role("button")
        .on_press(move |s: &mut State, _: &mut Tx| {
            if editing {
                s.close_handover_editor(false);
            } else {
                s.open_handover_editor();
            }
        })
}

fn editor_link(key: String, label: &str) -> El {
    text(label.to_string())
        .key(key)
        .font(theme::LABEL)
        .color(theme::soft())
        .hover_brightness(1.4)
        .cursor(Cursor::Pointer)
        .role("button")
        .nowrap()
}

fn editor_chip(key: String, label: String) -> El {
    row()
        .key(key)
        .h(28.0)
        .px(12.0)
        .radius(14.0)
        .items_center()
        .fill(Color::WHITE.alpha(0.075))
        .hover_fill(Color::WHITE.alpha(0.15))
        .cursor(Cursor::Pointer)
        .role("button")
        .label(label.clone())
        .child(text(label).font(theme::LABEL).color(theme::text()).nowrap())
}

fn editor_done() -> El {
    row()
        .key("family-card/handovers/done")
        .h(30.0)
        .px(16.0)
        .radius(15.0)
        .items_center()
        .fill(Color::WHITE)
        .drop_shadow(0.0, 0.0, 22.0, Color::WHITE.alpha(0.28))
        .cursor(Cursor::Pointer)
        .role("button")
        .label("done")
        .on_press(|s: &mut State, _: &mut Tx| s.close_handover_editor(true))
        .child(
            text("done")
                .font(theme::COMMIT)
                .color(Color::BLACK)
                .nowrap(),
        )
}

fn handover_editor(ui: &FamilyCardUi, card: &FamilyCard, color: Color, text_color: Color) -> El {
    let Some(edit) = ui.handover_edit.as_ref() else {
        return el();
    };
    let manual = edit.mode == HandoverEditMode::Manual;
    let mut actions = row().gap(14.0).items_center();
    if manual {
        actions = actions.child(
            editor_link("family-card/handovers/reset".into(), "reset to auto")
                .on_press(|s: &mut State, _: &mut Tx| s.reset_handovers_to_auto()),
        );
    } else {
        actions = actions
            .child(
                editor_link("family-card/handovers/customize".into(), "customize")
                    .on_press(|s: &mut State, _: &mut Tx| s.customize_handovers()),
            )
            .child(
                editor_link("family-card/handovers/first-days".into(), "use first days")
                    .on_press(|s: &mut State, _: &mut Tx| s.use_first_day_handovers()),
            );
    }
    let mut panel = col()
        .key("family-card/handovers/editor")
        .w_full()
        .pt(26.0)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(16.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(text("handovers").font(theme::CAPTION).color(theme::dim()))
                        .child(
                            text(if manual { "manual" } else { "automatic" })
                                .font(theme::MONO_XS)
                                .color(if manual { text_color } else { theme::dim() }),
                        ),
                )
                .child(actions),
        );
    if let Some(model) = &edit.pick {
        panel = panel.child(
            text(format!("click a day for {model}"))
                .font(theme::LABEL)
                .color(text_color),
        );
    }
    let mut rows = col().key("family-card/handovers/rows").w_full().gap(2.0);
    if edit.rows.is_empty() {
        rows = rows.child(
            text(if manual {
                "no manual handovers yet"
            } else {
                "no automatic handovers"
            })
            .font(theme::LABEL)
            .color(theme::dim())
            .py(8.0),
        );
    }
    for h in &edit.rows {
        rows = rows.child(handover_row(ui, h, edit.mode, color, text_color));
    }
    panel = panel.child(rows);
    if manual {
        panel = panel.child(handover_add(card, &edit.rows));
    }
    panel.child(
        row().gap(8.0).mt(4.0).child(editor_done()).child(
            editor_chip("family-card/handovers/cancel".into(), "cancel".into())
                .on_press(|s: &mut State, _: &mut Tx| s.close_handover_editor(false)),
        ),
    )
}

fn handover_row(
    ui: &FamilyCardUi,
    h: &Handover,
    mode: HandoverEditMode,
    color: Color,
    text_color: Color,
) -> El {
    let manual = mode == HandoverEditMode::Manual;
    let editing = ui
        .handover_edit
        .as_ref()
        .is_some_and(|edit| edit.date_editing.as_deref() == Some(h.model.as_str()));
    let picked = ui
        .handover_edit
        .as_ref()
        .is_some_and(|edit| edit.pick.as_deref() == Some(h.model.as_str()));
    let mut line = row()
        .key(format!("family-card/handovers/row/{}", h.model))
        .w_full()
        .h(36.0)
        .px(10.0)
        .py(4.0)
        .items_center()
        .gap(10.0)
        .radius(10.0)
        .hover_fill(Color::WHITE.alpha(0.035));
    line = line.child(
        el().size(7.0, 7.0)
            .radius(1.0)
            .fill(Color::WHITE)
            .rotate(0.785)
            .shadow(0.0, 8.0, color),
    );
    line = line.child(
        text(format!("→ {}", h.model))
            .font(theme::MONO_SM)
            .color(text_color)
            .w(220.0)
            .truncate(),
    );
    if manual && editing {
        line = line
            .child(handover_date_field(&ui.handover_date, &h.model))
            .child(
                editor_chip(
                    format!("family-card/handovers/date-done/{}", h.model),
                    "set".into(),
                )
                .on_press(|s: &mut State, _: &mut Tx| s.commit_handover_date()),
            )
            .child(
                editor_link(
                    format!("family-card/handovers/date-cancel/{}", h.model),
                    "cancel",
                )
                .on_press(|s: &mut State, _: &mut Tx| s.cancel_handover_date_edit()),
            );
    } else {
        let date = text(format::short_date(&h.date))
            .font(theme::MONO_SM)
            .color(theme::soft());
        if manual {
            let model = h.model.clone();
            line = line.child(
                date.key(format!("family-card/handovers/date/{}", h.model))
                    .cursor(Cursor::Pointer)
                    .role("button")
                    .on_press(move |s: &mut State, _: &mut Tx| s.start_handover_date_edit(&model)),
            );
        } else {
            line = line.child(date);
        }
    }
    line = line.child(el().grow(1.0));
    if manual {
        let model = h.model.clone();
        line = line
            .child(
                editor_link(
                    format!("family-card/handovers/first/{}", h.model),
                    "first day",
                )
                .on_press({
                    let model = model.clone();
                    move |s: &mut State, _: &mut Tx| s.use_first_day_handover(&model)
                }),
            )
            .child(
                editor_link(
                    format!("family-card/handovers/place/{}", h.model),
                    if picked { "placing…" } else { "place" },
                )
                .on_press({
                    let model = model.clone();
                    move |s: &mut State, _: &mut Tx| s.arm_handover_pick(&model)
                }),
            )
            .child(remove_handover_button(&h.model));
    }
    line
}

fn handover_date_field(edit: &TextEdit, model: &str) -> El {
    let input = text_input(edit, theme::MONO_SM)
        .key(format!("family-card/handovers/date-field/{model}"))
        .label("handover date")
        .color(theme::text())
        .placeholder("YYYY-MM-DD", theme::axis())
        .single_line()
        .caret_blink(false)
        .w(120.0)
        .on_edit(|s: &mut State| &mut s.families.card.as_mut().unwrap().handover_date)
        .on_submit(|s: &mut State, _: &mut Tx| s.commit_handover_date());
    row()
        .h(28.0)
        .px(10.0)
        .radius(14.0)
        .items_center()
        .fill(Color::WHITE.alpha(0.08))
        .child(input)
}

fn remove_handover_button(model: &str) -> El {
    col()
        .key(format!("family-card/handovers/remove/{model}"))
        .size(24.0, 24.0)
        .radius(12.0)
        .center()
        .hover_fill(Color::WHITE.alpha(0.12))
        .cursor(Cursor::Pointer)
        .role("button")
        .label(format!("remove {model}"))
        .on_press({
            let model = model.to_string();
            move |s: &mut State, _: &mut Tx| s.remove_handover_model(&model)
        })
        .child(glyphs::cross(theme::dim()))
}

fn handover_add(card: &FamilyCard, rows: &[Handover]) -> El {
    let mut chips = row().w_full().gap(6.0).flex_wrap();
    let mut any = false;
    for m in &card.model_starts {
        if m.first_date.is_none() || rows.iter().any(|h| h.model == m.model) {
            continue;
        }
        any = true;
        let model = m.model.clone();
        chips = chips.child(
            editor_chip(
                format!("family-card/handovers/add/{}", m.model),
                m.model.clone(),
            )
            .on_press(move |s: &mut State, _: &mut Tx| s.add_handover_model(model.clone())),
        );
    }
    col()
        .key("family-card/handovers/add")
        .w_full()
        .gap(8.0)
        .child(
            text(if any {
                "add a model"
            } else {
                "all models marked"
            })
            .font(theme::LABEL)
            .color(theme::dim()),
        )
        .child(chips)
}

fn model_order(card: &FamilyCard) -> Vec<usize> {
    let mut order: Vec<usize> = (0..card.models.len()).collect();
    order.sort_by(|&a, &b| {
        let a = &card.models[a];
        let b = &card.models[b];
        a.first_ts
            .unwrap_or(i64::MAX)
            .cmp(&b.first_ts.unwrap_or(i64::MAX))
            .then(b.tokens.cmp(&a.tokens))
            .then_with(|| a.model.cmp(&b.model))
    });
    order
}

fn line_of_models(s: &State, card: &FamilyCard, color: Color, text_color: Color) -> El {
    let order = model_order(card);
    let max_strip = card
        .models
        .iter()
        .map(family_chart::strip_max)
        .fold(0.0, f32::max);
    let cols = [2.2, 1.8, 1.3, 0.75, 0.55, 0.7, 0.9, 0.75].map(|w| GridTrack::new(0.0, w));
    let hover = s.families.strip_hover.as_ref().and_then(|(name, k)| {
        card.models
            .iter()
            .find(|m| &m.model == name)
            .and_then(|m| family_chart::bucket_text(m, *k))
    });
    let mut head = row()
        .gap(8.0)
        .px(14.0)
        .mb(12.0)
        .child(
            text("line of models")
                .font(theme::CAPTION)
                .color(theme::dim()),
        )
        .child(
            text(card.models.len().to_string())
                .font(theme::MONO_SM)
                .color(theme::figure()),
        );
    if let Some(h) = hover {
        head = head.child(text(h).font(theme::LABEL).color(theme::soft()).ml(12.0));
    }
    let mut box_el = col()
        .key("family-card/models")
        .w_full()
        .px(42.0)
        .pt(46.0)
        .child(head);
    box_el = box_el.child(
        row()
            .grid_columns(&cols)
            .px(10.0)
            .pb(10.0)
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
                text("calls")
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
                text("in family")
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
    let now = jiff::Timestamp::now().as_millisecond();
    for i in order {
        let m = &card.models[i];
        let share = if card.tokens > 0 {
            m.tokens as f64 / card.tokens as f64
        } else {
            0.0
        };
        box_el = box_el.child(
            row()
                .key(format!("family-card/model/{}", m.model))
                .grid_columns(&cols)
                .items_center()
                .px(10.0)
                .py(9.0)
                .radius(10.0)
                .hover_fill(Color::WHITE.alpha(0.035))
                .cursor(Cursor::Pointer)
                .on_press({
                    let name = m.model.clone();
                    move |s: &mut State, _: &mut rune::Tx| s.open_card(name.clone())
                })
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .min_w(0.0)
                        .child(
                            text(m.model.clone())
                                .font(theme::CAPTION)
                                .color(text_color)
                                .truncate(),
                        )

                )
                .child(family_chart::strip(
                    m,
                    max_strip,
                    color,
                    &format!("family-card/strip/{}", m.model),
                ))
                .child(
                    text(
                        m.harnesses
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
                    text(format::tokens(m.tokens))
                        .font(theme::MONO_SM)
                        .color(theme::bright())
                        .align(Align::End),
                )
                .child(
                    text(format::grouped(m.calls))
                        .font(theme::MONO_SM)
                        .color(theme::soft())
                        .align(Align::End),
                )
                .child(
                    text(format::cost(m.cost_usd))
                        .font(theme::MONO_SM)
                        .color(theme::soft())
                        .align(Align::End),
                )
                .child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .pl(16.0)
                        .items_center()
                        .gap(6.0)
                        .child(
                            el().w(24.0)
                                .h(4.0)
                                .radius(2.0)
                                .fill(Color::WHITE.alpha(0.06))
                                .child(el().h(4.0).radius(2.0).w_frac(share as f32).fill(color)),
                        )
                        .child(
                            text(format::share(share))
                                .font(theme::MONO_SM)
                                .color(theme::soft())
                                .grow(1.0)
                                .align(Align::End),
                        ),
                )
                .child(
                    text(
                        m.last_ts
                            .map(|t| format::ago(t, now))
                            .unwrap_or_else(|| "—".into()),
                    )
                    .font(theme::LABEL)
                    .color(if m.last_ts.is_some_and(|t| now - t < 2 * 86_400_000) {
                        theme::live()
                    } else {
                        theme::dim()
                    })
                    .align(Align::End),
                ),
        );
    }
    box_el
}

fn heading(label: &str) -> El {
    text(label.to_string())
        .font(theme::CAPTION)
        .color(theme::dim())
}

fn th(label: &str, align: Align) -> El {
    text(label.to_string())
        .font(theme::LABEL)
        .color(theme::axis())
        .align(align)
        .w_full()
        .px(10.0)
        .pb(10.0)
}

fn td(value: String, lead: bool) -> El {
    let t = text(value).align(Align::End).w_full().px(10.0).py(9.0);
    if lead {
        t.font(theme::MONO_CELL).color(theme::bright())
    } else {
        t.font(theme::MONO_SM).color(theme::dim())
    }
}

fn harnesses(card: &FamilyCard) -> El {
    let total = card.tokens.max(1) as f32;
    let cols = [44.0, 20.0, 18.0, 18.0].map(|w| GridTrack::new(0.0, w));
    let bar = row()
        .key("family-card/harnesses/bar")
        .w_full()
        .h(6.0)
        .gap(3.0)
        .mb(16.0)
        .children(card.harnesses.iter().map(|h| {
            let c = theme::source_color(&h.source);
            el().key(format!("family-card/harnesses/bar/{}", h.source))
                .h(6.0)
                .radius(3.0)
                .w_frac((h.tokens as f32 / total - 0.004).max(0.004))
                .fill(c)
                .shadow(0.0, 12.0, c.alpha(0.7))
        }));
    let mut table = col().key("family-card/harnesses/table").w_full().child(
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
                .key(format!("family-card/harness/{}", h.source))
                .grid_columns(&cols)
                .items_center()
                .radius(12.0)
                .hover_fill(Color::WHITE.alpha(0.04))
                .child(
                    row()
                        .px(10.0)
                        .py(7.0)
                        .child(marks::capsule(&h.source, None)),
                )
                .child(td(format::tokens(h.tokens), true))
                .child(td(format::grouped(h.calls), false))
                .child(td(format::cost(h.cost_usd), false)),
        );
    }
    col()
        .key("family-card/harnesses")
        .w_full()
        .child(heading("harnesses").mb(14.0))
        .child(bar)
        .child(table)
}

fn project_order(s: &State) -> Vec<usize> {
    let (Some(ui), Some(card)) = (s.families.card.as_ref(), s.families.card_page()) else {
        return Vec::new();
    };
    let needle = ui.search.text.to_lowercase();
    let mut order: Vec<usize> = (0..card.projects.len())
        .filter(|&i| needle.is_empty() || card.projects[i].project.to_lowercase().contains(&needle))
        .collect();
    order.sort_by(|&a, &b| match ui.project_sort {
        FamilyProjectSort::Tokens => card.projects[b].tokens.cmp(&card.projects[a].tokens),
        FamilyProjectSort::Cost => card.projects[b]
            .cost_usd
            .unwrap_or(0.0)
            .total_cmp(&card.projects[a].cost_usd.unwrap_or(0.0)),
    });
    order
}

fn project_name(path: &str) -> &str {
    tt_core::project_id::folder_name(path).unwrap_or(path)
}

const PROJECT_WEIGHTS: [f32; 5] = [3.2, 1.8, 1.2, 1.3, 1.4];

fn project_row(s: &State, i: usize) -> El {
    let order = project_order(s);
    let Some(card) = s.families.card_page() else {
        return el();
    };
    let Some(p) = order.get(i).and_then(|&k| card.projects.get(k)) else {
        return el();
    };
    let colors = theme::ProjectColors::new(card.project_pins.iter().map(String::as_str));
    let color = colors.color(&p.project, p.paint.pin.as_deref(), p.paint.slot);
    let now = jiff::Timestamp::now().as_millisecond();
    let project = p.project.clone();
    row()
        .w_full()
        .h(PROJECT_ROW)
        .grid_columns(&PROJECT_WEIGHTS.map(|w| GridTrack::new(0.0, w)))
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
                .child(
                    el().size(7.0, 7.0)
                        .radius(3.5)
                        .fill(color)
                        .shadow(0.0, 8.0, color),
                )
                .child(
                    text(project_name(&p.project).to_string())
                        .font(theme::CAPTION)
                        .color(theme::text())
                        .truncate(),
                ),
        )
        .child(
            text(p.mostly.clone().unwrap_or_else(|| "—".into()))
                .font(theme::LABEL)
                .color(theme::family_text(&card.family, card.color_rank))
                .truncate(),
        )
        .child(td(format::tokens(p.tokens), true))
        .child(td(format::cost(p.cost_usd), false))
        .child(td(
            p.last_ts
                .map(|t| format::day_ago(t, now))
                .unwrap_or_else(|| "—".into()),
            false,
        ))
}

fn projects(s: &State, ui: &FamilyCardUi, card: &FamilyCard) -> El {
    let order = project_order(s);
    let sorts = row().gap(8.0).children(
        [
            (FamilyProjectSort::Tokens, "by tokens"),
            (FamilyProjectSort::Cost, "by cost"),
        ]
        .map(|(sort, label)| {
            nav_word(
                format!("family-card/sort/{label}"),
                label,
                ui.project_sort == sort,
                theme::NAV_SM,
                move |s: &mut State, _: &mut rune::Tx| {
                    if let Some(card) = s.families.card.as_mut() {
                        card.project_sort = sort;
                    }
                },
            )
        }),
    );
    let search = crate::shell::search_field(
        &ui.search,
        "find a project",
        "family-card/search",
        |s| &mut s.families.card.as_mut().unwrap().search,
    );
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        &card.family,
        card.range.label(),
        ui.project_sort == FamilyProjectSort::Cost,
        ui.search.text.len(),
        card.projects.len(),
    )
        .hash(&mut h);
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
                match (s.families.card_page(), order.get(i)) {
                    (Some(card), Some(&k)) => {
                        Cow::Owned(format!("fp/{}", card.projects[k].project))
                    }
                    _ => Cow::Owned(format!("fp/{i}")),
                }
            },
            project_row,
        )
        .virtual_rows_version(version);
    let list = col()
        .key(format!("family-card/projects/list/{}", card.family))
        .w_full()
        .h(300.0 - 28.0)
        .scroll(rune::ScrollSpec::default())
        .mask_linear(std::f32::consts::PI, [(0.0, 1.0), (0.82, 1.0), (1.0, 0.0)])
        .child(rows);
    col()
        .key("family-card/projects/box")
        .w_full()
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .mb(14.0)
                .child(
                    row().gap(8.0).child(heading("projects")).child(
                        text(card.projects.len().to_string())
                            .font(theme::MONO_SM)
                            .color(theme::figure()),
                    ),
                )
                .child(row().gap(18.0).items_center().child(sorts).child(search)),
        )
        .child(
            row()
                .w_full()
                .grid_columns(&PROJECT_WEIGHTS.map(|w| GridTrack::new(0.0, w)))
                .child(th("project", Align::Start))
                .child(th("mostly", Align::Start))
                .child(th("tokens", Align::End))
                .child(th("est. cost", Align::End))
                .child(th("last used", Align::End)),
        )
        .child(list)
}

fn achievements(card: &FamilyCard) -> El {
    if card.achievements.is_empty() {
        return el().key("family-card/achievements").h(56.0);
    }
    let now = jiff::Timestamp::now().as_millisecond();
    col()
        .key("family-card/achievements")
        .w_full()
        .px(GUTTER)
        .pt(46.0)
        .pb(56.0)
        .child(heading("achievements").mb(20.0))
        .child(
            row()
                .w_full()
                .gaps(24.0, 8.0)
                .flex_wrap()
                .children(card.achievements.iter().map(|a| {
                    let when = a
                        .earned_ts
                        .map(|t| format!("earned {}", format::day_or_month(t, now)))
                        .unwrap_or_else(|| "current standing".into());
                    col()
                        .key(format!(
                            "family-card/ach/{}/{}",
                            a.kind,
                            a.tier.as_deref().unwrap_or("")
                        ))
                        .w(120.0)
                        .items_center()
                        .child(glyphs::medallion(&a.kind, a.tier.as_deref()))
                        .child(
                            text(a.title.to_lowercase())
                                .font(theme::CAPTION)
                                .color(theme::bright())
                                .mt(6.0)
                                .align(Align::Center),
                        )
                        .child(
                            text(a.value.to_lowercase())
                                .font(theme::LABEL)
                                .color(theme::soft())
                                .mt(5.0)
                                .align(Align::Center),
                        )
                        .child(
                            text(when)
                                .font(theme::MONO_XS)
                                .color(theme::axis())
                                .mt(5.0)
                                .align(Align::Center),
                        )
                })),
        )
}
