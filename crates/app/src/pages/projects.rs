//! Projects: the range's top project, its newest, what it all cost and how
//! many were busy this week; the days they shared, stacked; then every
//! project in one table that sorts by any figure, filters by stack tag and
//! search, and lights its project in the chart when hovered. A row opens the
//! project's card; its dot pins a colour.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rune::{Align, Color, Cursor, Cx, El, GridTrack, col, el, row, text};
use tt_core::pages::projects::{ProjectRow, ProjectsPage};

use crate::format;
use crate::pages::models::{range_text, search_field};
use crate::pages::overview::waiting;
use crate::shell::{figure, nav_word, rise};
use crate::state::{MODEL_RANGES, Page, ProjectsSort, ProjectsUi, State};
use crate::theme::{self, GUTTER, ProjectColors};
use crate::aurora::Palette;
use crate::widgets::marks::{self, Tints};
use crate::widgets::project_stack::{self, Look};
use crate::widgets::glyphs;

/// How the page colours its projects right now: stored pins with any just
/// picked, the rest by auto slot in rank order (as `pages::project_palette`).
pub struct Paints {
    pub colors: ProjectColors,
    /// Each row's pin and auto slot.
    pub rows: Vec<(Option<String>, Option<usize>)>,
}

impl Paints {
    pub fn new(page: &ProjectsPage, ui: &ProjectsUi) -> Paints {
        let mut slot = 0;
        let rows: Vec<(Option<String>, Option<usize>)> = page
            .rows
            .iter()
            .map(|r| {
                let pin = ui.pin_of(&r.project, r.paint.pin.as_deref()).map(str::to_string);
                let auto = (pin.is_none() && r.project != "unknown").then(|| {
                    slot += 1;
                    slot - 1
                });
                (pin, auto)
            })
            .collect();
        let colors = ProjectColors::new(rows.iter().filter_map(|r| r.0.as_deref()));
        Paints { colors, rows }
    }

    pub fn color(&self, page: &ProjectsPage, i: usize) -> Color {
        let (pin, slot) = &self.rows[i];
        self.colors.color(&page.rows[i].project, pin.as_deref(), *slot)
    }

    pub fn named(&self, page: &ProjectsPage, i: usize) -> bool {
        let (pin, slot) = &self.rows[i];
        self.colors.named(&page.rows[i].project, pin.as_deref(), *slot)
    }
}

/// Which rows the stack filter lets through.
fn shown(page: &ProjectsPage, ui: &ProjectsUi) -> Vec<bool> {
    page.rows
        .iter()
        .map(|r| match &ui.stack {
            Some(tag) => ui.stack_of(&r.project, &r.stack).iter().any(|t| t == tag),
            None => true,
        })
        .collect()
}

/// A path as people read it: the home folder as `~`.
pub fn display_path(path: &str) -> String {
    static HOME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let home = HOME.get_or_init(|| dirs::home_dir().and_then(|h| h.to_str().map(|s| tt_core::project_id::trim_end(s).to_string())));
    match home {
        Some(home) if !home.is_empty() && path.starts_with(home.as_str()) => format!("~{}", &path[home.len()..]),
        _ => path.to_string(),
    }
}

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

/// Shown rows busy in the last seven days.
fn active_week(page: &ProjectsPage, shown: &[bool]) -> usize {
    let week = now_ms() - 7 * 86_400_000;
    page.rows.iter().zip(shown).filter(|(r, s)| **s && r.last_ts.is_some_and(|t| t >= week)).count()
}

fn cost_of(page: &ProjectsPage, shown: &[bool]) -> Option<f64> {
    let costs: Vec<f64> = page.rows.iter().zip(shown).filter(|(_, s)| **s).filter_map(|(r, _)| r.cost_usd).collect();
    (!costs.is_empty()).then(|| costs.iter().sum())
}

/// The figures that count when the page arrives, its range moves or a
/// stack filter narrows it, by key.
pub fn figures(page: &ProjectsPage, ui: &ProjectsUi) -> Vec<(String, f64)> {
    let shown = shown(page, ui);
    vec![
        ("projects/stat/cost".to_string(), cost_of(page, &shown).unwrap_or(0.0)),
        ("projects/stat/week".to_string(), active_week(page, &shown) as f64),
    ]
}

/// The colours behind a project page: the open card's, or the list's top
/// projects'.
pub fn palette(s: &State) -> Option<Palette> {
    if s.page != Page::Projects {
        return None;
    }
    if s.projects.card.is_some() {
        return crate::pages::project_card::palette(s);
    }
    let page = s.projects.page.as_deref()?;
    let shown = shown(page, &s.projects);
    let paints = Paints::new(page, &s.projects);
    let top = (0..page.rows.len()).filter(|&i| shown[i] && page.rows[i].project != "unknown");
    Palette::ranked(top.map(|i| paints.color(page, i)))
}

fn value(r: &ProjectRow, sort: ProjectsSort) -> f64 {
    match sort {
        ProjectsSort::Sessions => r.sessions as f64,
        ProjectsSort::Calls => r.calls as f64,
        ProjectsSort::Tokens => r.tokens as f64,
        ProjectsSort::Cost => r.cost_usd.unwrap_or(0.0),
        ProjectsSort::Last => r.last_ts.unwrap_or(0) as f64,
    }
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let Some(page) = s.projects.page.as_deref() else {
        return waiting(s);
    };
    let ui = &s.projects;
    let shown = shown(page, ui);
    let paints = Paints::new(page, ui);
    let colors: Vec<Color> = (0..page.rows.len()).map(|i| paints.color(page, i)).collect();
    let named: Vec<bool> = (0..page.rows.len()).map(|i| paints.named(page, i)).collect();
    let pinned: Vec<bool> = paints.rows.iter().map(|r| r.0.is_some()).collect();
    let names: Vec<String> = page.rows.iter().map(|r| r.name.clone()).collect();
    let lit = ui.row_hover.as_ref().and_then(|p| page.rows.iter().position(|r| &r.project == p)).filter(|&i| shown[i]);
    let look = Look {
        page,
        shown: &shown,
        colors: &colors,
        named: &named,
        pinned: &pinned,
        names: &names,
        highlight_pinned: ui.highlight_pinned,
        lit,
    };
    col()
        .key("projects")
        .w_full()
        .child(rise(head(s, page, &shown), 0))
        .child(rise(stats(s, page, &shown, &colors), 1))
        .child(rise(chart(s, &look, &pinned), 2))
        .child(rise(table(s, page, &shown, &paints), 3))
}

fn head(s: &State, page: &ProjectsPage, shown: &[bool]) -> El {
    let ui = &s.projects;
    let n = shown.iter().filter(|x| **x).count();
    let calls: i64 = page.rows.iter().zip(shown).filter(|(_, s)| **s).map(|(r, _)| r.calls).sum();
    let count = match &ui.stack {
        Some(tag) => format!("{n} of {} projects · tagged {tag}", page.rows.len()),
        None => format!("{n} projects"),
    };
    let ranges = row().gap(10.0).children(MODEL_RANGES.map(|r| {
        nav_word(format!("projects/range/{}", r.label()), r.label(), ui.range == r, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
            s.set_projects_range(r);
        })
    }));
    row()
        .key("projects/head")
        .w_full()
        .px(GUTTER)
        .pt(40.0)
        .items_end()
        .justify_between()
        .gap(40.0)
        .child(
            col()
                .child(text("projects").font(theme::TITLE).color(theme::bright()).text_shadow(0.0, 0.0, 40.0, Color::WHITE.alpha(0.14)))
                .child(
                    text(format!("{count} · {} calls · {}", format::grouped(calls), range_text(ui.range)))
                        .font(theme::CAPTION)
                        .color(theme::soft())
                        .mt(10.0),
                ),
        )
        .child(ranges.pb(2.0))
}

fn stats(s: &State, page: &ProjectsPage, shown: &[bool], colors: &[Color]) -> El {
    let label = |t: String| text(t).font(theme::LABEL).color(theme::dim()).mt(9.0);
    let named: Vec<usize> = (0..page.rows.len()).filter(|&i| shown[i] && page.rows[i].project != "unknown").collect();
    let mut stats = row().key("projects/stats").w_full().px(GUTTER).pt(34.0).items_end().justify_between().gap(40.0);
    if let Some(&top) = named.first() {
        let r = &page.rows[top];
        let c = colors[top];
        stats = stats.child(
            col()
                .key("projects/stat/top")
                .max_w(320.0)
                .child(
                    row()
                        .items_center()
                        .gap(10.0)
                        .child(glyphs::crown(c, 18.0))
                        .child(text(r.name.clone()).font(theme::STAT_NAME).color(c.mix(Color::WHITE, 0.15)).text_shadow(0.0, 0.0, 18.0, c).truncate()),
                )
                .child(label(format!("top project · {} tokens", format::tokens(r.tokens)))),
        );
    }
    if let Some(&newest) = named.iter().max_by_key(|&&i| (page.rows[i].first_seen, std::cmp::Reverse(i))) {
        let r = &page.rows[newest];
        let since = r.first_seen.map(|t| format::day_or_month(t, now_ms())).unwrap_or_else(|| "—".into());
        stats = stats.child(
            col()
                .key("projects/stat/newest")
                .max_w(280.0)
                .child(text(r.name.clone()).font(theme::STAT_NAME).color(theme::bright()).truncate())
                .child(label(format!("newest · first seen {since}"))),
        );
    }
    let cost = cost_of(page, shown);
    let dearest = named.iter().filter(|&&i| page.rows[i].cost_usd.is_some()).max_by(|&&a, &&b| {
        page.rows[a].cost_usd.unwrap_or(0.0).total_cmp(&page.rows[b].cost_usd.unwrap_or(0.0))
    });
    let show_cost = |v: f64| format::cost(cost.map(|_| v));
    let c = cost.unwrap_or(0.0);
    stats = stats.child(
        col()
            .key("projects/stat/cost")
            .child(figure("projects/stat/cost/value", show_cost(s.counted("projects/stat/cost", c)), show_cost(c), theme::CARD_STAT, theme::bright()))
            .child(label(match dearest {
                Some(&i) => format!("est. cost · most on {}", page.rows[i].name),
                None => "est. cost".into(),
            })),
    );
    let week = active_week(page, shown);
    let of = shown.iter().filter(|x| **x).count();
    let show_n = |v: f64| format!("{}", v.round() as i64);
    stats.child(
        col()
            .key("projects/stat/week")
            .child(
                row()
                    .items_end()
                    .child(figure(
                        "projects/stat/week/value",
                        show_n(s.counted("projects/stat/week", week as f64)),
                        show_n(week as f64),
                        theme::CARD_STAT,
                        theme::bright(),
                    ))
                    .child(text(format!("of {of}")).font(theme::BODY).color(theme::axis()).ml(7.0).mb(1.0)),
            )
            .child(label("active this week".into())),
    )
}

fn chart(s: &State, look: &Look, pinned: &[bool]) -> El {
    let ui = &s.projects;
    let any_pin = pinned.iter().zip(look.shown).any(|(p, s)| *p && *s);
    let mut bar = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(
            row()
                .gap(8.0)
                .child(text("daily tokens by project").font(theme::CAPTION).color(theme::dim()))
                .child(text(project_stack::span(look).unwrap_or_default()).font(theme::MONO_SM).color(theme::axis())),
        );
    if any_pin {
        bar = bar.child(nav_word(
            "projects/highlight".into(),
            "highlight pinned",
            ui.highlight_pinned,
            theme::NAV_SM,
            |s: &mut State, _: &mut rune::Tx| s.toggle_highlight_pinned(),
        ));
    }
    col().key("projects/chart").w_full().px(GUTTER).pt(40.0).child(bar).child(project_stack::view(look, ui.hover))
}

/// The table's columns: project, models, sessions, model calls, tokens,
/// est. cost, last active. Each has the width its content needs and a share
/// of what is left.
fn columns() -> [GridTrack; 7] {
    [
        GridTrack::new(280.0, 2.2),
        GridTrack::new(210.0, 1.2),
        GridTrack::new(72.0, 0.45),
        GridTrack::new(92.0, 0.5),
        GridTrack::new(80.0, 0.55),
        GridTrack::new(84.0, 0.5),
        GridTrack::new(100.0, 0.55),
    ]
}

fn cell() -> El {
    row().px(10.0).py(10.0).items_center().min_w(0.0)
}

fn figure_cell(shown: String, lead: bool) -> El {
    let t = text(shown).align(Align::End).w_full();
    cell().child(if lead { t.font(theme::MONO_LEAD).color(theme::bright()) } else { t.font(theme::MONO_SM).color(theme::dim()) })
}

/// The rows in table order: biggest (or latest) first under the sort, ties
/// by tokens then name, so the order never flickers.
fn order(page: &ProjectsPage, shown: &[bool], ui: &ProjectsUi) -> Vec<usize> {
    let query = ui.search.text.trim().to_lowercase();
    let mut rows: Vec<usize> = (0..page.rows.len())
        .filter(|&i| shown[i])
        .filter(|&i| {
            let r = &page.rows[i];
            query.is_empty() || r.name.to_lowercase().contains(&query) || r.project.to_lowercase().contains(&query)
        })
        .collect();
    rows.sort_by(|&a, &b| {
        let (x, y) = (&page.rows[a], &page.rows[b]);
        value(y, ui.sort).total_cmp(&value(x, ui.sort)).then(y.tokens.cmp(&x.tokens)).then_with(|| x.name.cmp(&y.name))
    });
    rows
}

fn table(s: &State, page: &ProjectsPage, shown: &[bool], paints: &Paints) -> El {
    let ui = &s.projects;
    let rows = order(page, shown, ui);
    // Models coloured as everywhere: by family, unbranded ones by their
    // rank across the page.
    let mut totals: std::collections::HashMap<&str, i64> = std::collections::HashMap::new();
    for r in &page.rows {
        for (m, t) in &r.models {
            *totals.entry(m.as_str()).or_default() += t;
        }
    }
    let mut ranked: Vec<(&str, i64)> = totals.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let tints = Tints::new(ranked.iter().map(|m| m.0));

    let heading = |label: &str, on: Option<ProjectsSort>, align: Align| {
        let active = on.is_some() && on == Some(ui.sort);
        let mut t = cell().child(
            text(label.to_string()).font(theme::LABEL).color(if active { theme::text() } else { theme::axis() }).align(align).w_full(),
        );
        if let Some(x) = on {
            t = t.key(format!("projects/sort/{label}")).cursor(Cursor::Pointer).role("button").on_press(move |s: &mut State| s.projects.sort = x);
        }
        t.pt(0.0).pb(10.0)
    };
    let header = row()
        .key("projects/table/head")
        .w_full()
        .grid_columns(&columns())
        .linear_gradient(std::f32::consts::PI, [(0.0, theme::bg()), (0.66, theme::bg()), (1.0, Color::TRANSPARENT)])
        .pb(16.0)
        .sticky_top(0.0)
        .child(heading("project", None, Align::Start))
        .child(heading("models", None, Align::Start))
        .child(heading("sessions", Some(ProjectsSort::Sessions), Align::End))
        .child(heading("model calls", Some(ProjectsSort::Calls), Align::End))
        .child(heading("tokens", Some(ProjectsSort::Tokens), Align::End))
        .child(heading("est. cost", Some(ProjectsSort::Cost), Align::End))
        .child(heading("last active", Some(ProjectsSort::Last), Align::End));

    let now = now_ms();
    let mut version = DefaultHasher::new();
    (ui.sort, ui.stack.as_deref(), ui.search.text.trim(), ui.picking.as_deref(), now / 60_000, rows.len()).hash(&mut version);
    for &i in &rows {
        let r = &page.rows[i];
        let c = if paints.named(page, i) { paints.color(page, i) } else { Color::srgb(0x5a5a5a) };
        (
            &r.project,
            &r.name,
            r.sessions,
            r.calls,
            r.tokens,
            r.cost_usd.map(f64::to_bits),
            r.last_ts,
            paints.rows[i].0.as_deref(),
            [c.r, c.g, c.b, c.a].map(f32::to_bits),
            ui.stack_of(&r.project, &r.stack),
        )
            .hash(&mut version);
        for (m, _) in r.models.iter().take(2) {
            (m, tints.of(m)).hash(&mut version);
        }
        r.models.len().hash(&mut version);
    }
    let body = rune::memo("projects/table/rows", version.finish(), || {
        let mut body = col().key("projects/table/rows").w_full().on_hover_change(|s: &mut State, inside, _tx| {
            if !inside && s.projects.row_hover.is_some() {
                s.projects.row_hover = None;
            }
        });
        for &i in &rows {
            body = body.child(project_row(s, page, i, paints, &tints, now));
        }
        if rows.is_empty() {
            let q = ui.search.text.trim();
            body = body.child(
                text(if q.is_empty() { "no project in this range".to_string() } else { format!("no project matches “{q}”") })
                    .font(theme::CAPTION)
                    .color(theme::dim())
                    .px(10.0)
                    .py(14.0),
            );
        }
        body
    });

    col()
        .key("projects/table")
        .w_full()
        .px(GUTTER)
        .pt(36.0)
        .pb(56.0)
        .child(
            row()
                .key("projects/table/bar")
                .w_full()
                .items_center()
                .justify_between()
                .gap(24.0)
                .mb(16.0)
                .child(stack_filter(s, page))
                .child(search_field(&ui.search, "find a project", "projects/search", |s: &mut State| &mut s.projects.search)),
        )
        .child(header)
        .child(body)
}

/// "stack · all · rust 5 · tauri 3": the eleven most used tags in the range.
fn stack_filter(s: &State, page: &ProjectsPage) -> El {
    let ui = &s.projects;
    let mut counts: Vec<(String, usize)> = Vec::new();
    for r in &page.rows {
        for t in ui.stack_of(&r.project, &r.stack) {
            match counts.iter_mut().find(|c| &c.0 == t) {
                Some(c) => c.1 += 1,
                None => counts.push((t.clone(), 1)),
            }
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut words = row()
        .key("projects/stacks")
        .items_end()
        .gaps(4.0, 6.0)
        .flex_wrap()
        .min_w(0.0)
        .child(text("stack").font(theme::LABEL).color(theme::axis()).mr(6.0).mb(12.0))
        .child(nav_word("projects/stack/all".into(), "all", ui.stack.is_none(), theme::NAV_SM, |s: &mut State, _: &mut rune::Tx| {
            s.set_stack_filter(None)
        }));
    for (tag, n) in counts.into_iter().take(11) {
        let on = ui.stack.as_deref() == Some(tag.as_str());
        let pick = tag.clone();
        words = words.child(
            row()
                .key(format!("projects/stack/{tag}/box"))
                .items_start()
                .child(nav_word(format!("projects/stack/{tag}"), &tag, on, theme::NAV_SM, move |s: &mut State, _: &mut rune::Tx| {
                    let next = if s.projects.stack.as_deref() == Some(pick.as_str()) { None } else { Some(pick.clone()) };
                    s.set_stack_filter(next)
                }))
                .child(text(n.to_string()).font(theme::MONO_XS).color(if on { theme::soft() } else { theme::axis() }).mt(5.0).ml(-2.0)),
        );
    }
    words
}

/// A project's colour dot: filled and glowing when pinned, a ring of its
/// auto colour otherwise. A press opens the swatches.
pub fn color_dot(key: String, size: f32, color: Color, pinned: bool, toggle: impl Fn(&mut State) + 'static) -> El {
    let d = el().key(key).size(size, size).radius(size / 2.0).cursor(Cursor::Pointer).role("button").hover_scale(1.25);
    let d = if pinned {
        d.fill(color).drop_shadow(0.0, 0.0, size, color).label("pinned colour, change it")
    } else {
        d.border(size * 0.2, color).label("automatic colour, pin one")
    };
    d.on_press(toggle)
}

/// The void's swatches and "auto", for pinning `project`'s colour.
pub fn swatches(key: &str, project: &str, gap: f32, close: fn(&mut State)) -> El {
    let mut row_el = row().key(format!("{key}/swatches")).items_center().gap(gap);
    for (hex, name) in theme::PIN_SWATCHES {
        let c = Color::srgb(hex);
        let project = project.to_string();
        row_el = row_el.child(
            el().key(format!("{key}/swatch/{name}"))
                .size(16.0, 16.0)
                .radius(8.0)
                .fill(c)
                .drop_shadow(0.0, 0.0, 8.0, c)
                .hover_scale(1.2)
                .cursor(Cursor::Pointer)
                .role("button")
                .label(format!("pin {name}"))
                .on_press(move |s: &mut State| {
                    s.pin_project(&project, Some(format!("#{hex:06x}")));
                    close(s);
                }),
        );
    }
    let project = project.to_string();
    row_el.child(
        text("auto")
            .key(format!("{key}/swatch/auto"))
            .font(theme::TAG)
            .color(theme::dim())
            .hover_brightness(1.6)
            .cursor(Cursor::Pointer)
            .role("button")
            .ml(6.0)
            .on_press(move |s: &mut State| {
                s.pin_project(&project, None);
                close(s);
            }),
    )
}

fn project_row(s: &State, page: &ProjectsPage, i: usize, paints: &Paints, tints: &Tints<'_>, now: i64) -> El {
    let ui = &s.projects;
    let r = &page.rows[i];
    let unknown = r.project == "unknown";
    let picking = ui.picking.as_deref() == Some(r.project.as_str());
    let (pin, _) = &paints.rows[i];
    let color = if paints.named(page, i) { paints.color(page, i) } else { Color::srgb(0x5a5a5a) };
    let key = format!("projects/row/{}", r.project);

    let mut line = row().items_center().gap(11.0).min_w(0.0);
    line = if unknown {
        line.child(el().size(11.0, 11.0))
    } else {
        let project = r.project.clone();
        line.child(color_dot(format!("{key}/dot"), 11.0, color, pin.is_some(), move |s: &mut State| {
            s.projects.picking = if s.projects.picking.as_deref() == Some(project.as_str()) { None } else { Some(project.clone()) };
        }))
    };
    line = line.child(text(r.name.clone()).font(theme::ROW_NAME).color(theme::text()).group_color(theme::bright()).truncate().shrink());
    let tags = ui.stack_of(&r.project, &r.stack);
    if !tags.is_empty() {
        line = line.child(row().gap(9.0).shrink_by(0.0).children(tags.iter().map(|t| {
            let on = ui.stack.as_deref() == Some(t.as_str());
            let pick = t.clone();
            text(t.clone())
                .key(format!("{key}/tag/{t}"))
                .font(theme::TAG)
                .color(if on { theme::bright() } else { theme::dim() })
                .hover_brightness(1.8)
                .cursor(Cursor::Pointer)
                .role("button")
                .on_press(move |s: &mut State| {
                    let next = if s.projects.stack.as_deref() == Some(pick.as_str()) { None } else { Some(pick.clone()) };
                    s.set_stack_filter(next);
                })
        })));
    }
    let mut name_cell = col().px(10.0).py(10.0).min_w(0.0).child(line);
    if picking {
        name_cell = name_cell.child(swatches(&key, &r.project, 8.0, |s| s.projects.picking = None).mt(7.0).ml(22.0));
    } else if !unknown {
        name_cell = name_cell.child(text(display_path(&r.project)).font(theme::MONO_XS).color(theme::axis()).truncate().mt(5.0).ml(22.0));
    }

    const SHOWN: usize = 2;
    let mut models = row().gap(6.0).items_center().children(r.models.iter().take(SHOWN).map(|(m, _)| marks::model_capsule(m, tints)));
    if r.models.len() > SHOWN {
        models = models.child(text(format!("+{}", r.models.len() - SHOWN)).font(theme::MONO_XS).color(theme::dim()));
    }

    let sort = ui.sort;
    let project = r.project.clone();
    let hovered = r.project.clone();
    row()
        .key(key)
        .w_full()
        .grid_columns(&columns())
        .items_center()
        .radius(12.0)
        .hover_fill(Color::WHITE.alpha(0.04))
        .hover_group()
        .cursor(Cursor::Pointer)
        .role("button")
        .label(r.name.clone())
        .on_press(move |s: &mut State| s.open_project(project.clone()))
        .on_hover_change(move |s: &mut State, inside, _tx| {
            if inside {
                if s.projects.row_hover.as_deref() != Some(hovered.as_str()) {
                    s.projects.row_hover = Some(hovered.clone());
                }
            } else if s.projects.row_hover.as_deref() == Some(hovered.as_str()) {
                s.projects.row_hover = None;
            }
        })
        .child(name_cell)
        .child(cell().clip_fade_x_edges(0.0, 16.0).child(models))
        .child(figure_cell(format::grouped(r.sessions), sort == ProjectsSort::Sessions))
        .child(figure_cell(format::grouped(r.calls), sort == ProjectsSort::Calls))
        .child(figure_cell(format::tokens(r.tokens), sort == ProjectsSort::Tokens))
        .child(figure_cell(format::cost(r.cost_usd), sort == ProjectsSort::Cost))
        .child(figure_cell(r.last_ts.map(|t| format::day_ago(t, now)).unwrap_or_else(|| "—".into()), sort == ProjectsSort::Last))
}
