//! Projects: every project with the folders that count under it, and the
//! folders that are ignored. Tick two to merge them, open one to pin its
//! colour or let a folder go.

use std::collections::BTreeMap;

use rune::{Color, Cursor, El, GridTrack, Tx, col, el, row, text};
use tt_core::pages::project_folders::{Folder, FoldersPage, Kind, Offer, Project, Why, ignore_rule};

use tt_core::project_id::{self, is_within};

use super::*;
use crate::pages::projects::display_path;
use crate::settings::date;
use crate::theme::ProjectColors;

/// Past the named colours, and where no project is.
fn plain() -> Color { Color::srgb(0x5a5a5a) }

struct Paints<'a> {
    page: &'a FoldersPage,
    colors: ProjectColors,
}

impl<'a> Paints<'a> {
    fn new(page: &'a FoldersPage) -> Self {
        Paints { page, colors: ProjectColors::new(page.colors.iter().map(String::as_str)) }
    }

    fn of(&self, p: &Project) -> Color {
        let pin = p.paint.pin.as_deref();
        if self.colors.named(&p.project, pin, p.paint.slot) { self.colors.color(&p.project, pin, p.paint.slot) } else { plain() }
    }

    fn named(&self, project: &str) -> Color {
        self.page.project(project).map_or(plain(), |p| self.of(p))
    }
}

pub fn wash(s: &State) -> Option<Color> {
    let ui = &s.settings;
    let page = ui.folders.as_deref()?;
    if ui.projects.show == Show::Ignored {
        return Some(plain());
    }
    let project = if ui.projects.merging() { ui.kept()?.to_string() } else { ui.open_project()?.project.clone() };
    Some(Paints::new(page).named(&project))
}

pub fn summary(page: &FoldersPage) -> String {
    let folders = page.folders.iter().filter(|f| f.project != "unknown").count();
    format!("{} · {}", plural(page.projects.len(), "project", "projects"), plural(folders, "folder", "folders"))
}

pub fn view(s: &State, frame: Frame) -> El {
    let ui = &s.settings;
    let Some(page) = ui.folders.as_deref() else { return el() };
    let paints = Paints::new(page);
    if ui.projects.show == Show::Ignored {
        return two_sides(frame, rules(s, page).view(frame, Some(add_rule(s))), rule(s, page, frame));
    }
    let pane = if ui.projects.merging() {
        merge(s, page, &paints, frame)
    } else if ui.projects.pane == Pane::Offers && !page.offers.is_empty() {
        offers(page, &paints, frame)
    } else {
        match ui.open_project() {
            Some(p) => project(s, page, p, paints.of(p), frame),
            None => col().child(text("no projects yet").font(theme::BODY).color(theme::dim())),
        }
    };
    two_sides(frame, list(s, page, &paints).view(frame, None), pane)
}

fn shows(page: &FoldersPage) -> Vec<(Show, usize)> {
    let gone = page.projects.iter().filter(|p| !p.exists).count();
    vec![(Show::All, page.projects.len()), (Show::Gone, gone), (Show::Ignored, page.rules.len())]
}

fn list<'a>(s: &'a State, page: &FoldersPage, paints: &Paints) -> List<'a> {
    let ui = &s.settings;
    let now = jiff::Timestamp::now().as_millisecond();
    let gone = ui.projects.show == Show::Gone;
    let typed = ui.projects.search.text.trim().to_lowercase();
    let says = |path: &str| display_path(path).to_lowercase().contains(&typed);
    let found = |p: &Project| p.name.to_lowercase().contains(&typed) || says(&p.project) || p.folders.iter().any(|&i| says(&page.folders[i].path));
    let mut projects: Vec<&Project> =
        page.projects.iter().filter(|p| !(gone && p.exists) && (typed.is_empty() || found(p))).collect();
    match ui.projects.order {
        Order::Tokens => {}
        Order::Name => projects.sort_by_key(|p| p.name.to_lowercase()),
        Order::Count => projects.sort_by_key(|p| std::cmp::Reverse(p.folders.len())),
        Order::When => projects.sort_by_key(|p| std::cmp::Reverse(p.last)),
    }
    let open = ui.open_project().map(|p| p.project.as_str());
    List {
        tab: Tab::Projects,
        ui: &ui.projects,
        shows: shows(page),
        hint: "find a project or folder",
        heads: ["project", "folders", "last used"],
        row_h: 46.0,
        waiting: (!page.offers.is_empty()).then(|| waiting(page)),
        items: projects
            .into_iter()
            .map(|p| Item {
                id: p.project.clone(),
                name: p.name.clone(),
                path: Some(display_path(&p.project)),
                color: paints.of(p),
                solid: p.paint.pin.is_some(),
                can_tick: true,
                dim: !p.exists,
                count: if p.folders.len() > 1 { p.folders.len().to_string() } else { String::new() },
                when: when(p.last, now),
                tokens: p.tokens,
                current: open == Some(p.project.as_str()),
            })
            .collect(),
    }
}

// ── one project ─────────────────────────────────────────────────────────

/// A line among a project's folders: the folder, and what it adds up to with
/// the ones beneath it that aren't listed on their own.
struct Branch<'a> {
    folder: &'a Folder,
    tokens: i64,
    last: i64,
}

fn project(s: &State, page: &FoldersPage, p: &Project, color: Color, frame: Frame) -> El {
    let on_disk = project_id::is_folder(&p.project);
    let mut about = if on_disk { display_path(&p.project) } else { "no folder of its own".into() };
    if !p.exists {
        about += " · this folder is gone";
    }
    if let Some(remote) = &p.remote {
        about += &format!(" · {remote}");
    }
    let folder = p.project.clone();
    let mut acts = row().flex_wrap().gap(8.0).mt(20.0).child({
        let folder = folder.clone();
        button("settings/merge-with", Some(Act::Merge), "merge with…").on_press(move |s: &mut State, tx: &mut Tx| s.settings_merge_with(&folder, tx))
    });
    if on_disk && p.exists {
        acts = acts.child(reveal(button("settings/reveal", Some(Act::Folder), "show in finder"), folder.clone()));
    }
    if p.apart {
        acts = acts.child(button("settings/regroup", Some(Act::Group), "group automatically").on_press(move |s: &mut State| s.regroup_project(&folder)));
    }
    let mut folders = lines("settings/folders", frame.pane).grow(1.0).mt(10.0).pb(44.0);
    let unfolded = s.settings.unfolded.contains(&p.project);
    for (kind, says) in [(Kind::Inside, "in this folder"), (Kind::Worktree, "worktrees"), (Kind::Moved, "used to be at"), (Kind::Merged, "merged in")] {
        let here: Vec<&Folder> = p.folders.iter().map(|&i| &page.folders[i]).filter(|f| f.kind() == kind).collect();
        if let Some(group) = group(p, kind, says, &here, unfolded) {
            folders = folders.child(group);
        }
    }
    col()
        .key("settings/project")
        .child(title(&p.name))
        .child(sub(about).mt(6.0))
        .child(acts)
        .child(colours(p, color))
        .child(folders)
}

/// A button that shows `path` where it is.
fn reveal(button: El, path: String) -> El {
    button.on_press(move |_: &mut State, tx: &mut Tx| super::reveal(&path, tx))
}

/// The swatches a project can be pinned to; "auto" lets it take its turn.
fn colours(p: &Project, color: Color) -> El {
    let pinned = p.paint.pin.as_deref().map(str::to_lowercase);
    let mut line = row()
        .items_center()
        .gap(4.0)
        .mt(22.0)
        .h(26.0)
        .child(text("colour").font(theme::CAPTION).color(theme::dim()).mr(8.0));
    for (hex, name) in theme::PIN_SWATCHES {
        let c = Color::srgb(hex);
        let on = pinned.as_deref() == Some(format!("#{hex:06x}").as_str());
        let project = p.project.clone();
        line = line.child(
            col()
                .key(format!("settings/colour/{name}"))
                .size(25.0, 25.0)
                .radius(12.5)
                .center()
                .border(1.5, if on { c } else { c.alpha(0.0) })
                .cursor(Cursor::Pointer)
                .role("radio")
                .label(format!("pin {name}"))
                .hover_scale(1.12)
                .on_press(move |s: &mut State| s.color_project(&project, Some((hex, name))))
                .child(el().size(16.0, 16.0).radius(8.0).fill(c).drop_shadow(0.0, 0.0, if on { 14.0 } else { 7.0 }, c)),
        );
    }
    // A pin from TokenTrail 1 may be none of these.
    let other = pinned.is_some() && !theme::PIN_SWATCHES.iter().any(|(hex, _)| pinned.as_deref() == Some(format!("#{hex:06x}").as_str()));
    if other {
        line = line.child(
            col()
                .key("settings/colour/other")
                .size(25.0, 25.0)
                .radius(12.5)
                .center()
                .border(1.5, color)
                .child(el().size(16.0, 16.0).radius(8.0).fill(color)),
        );
    }
    let project = p.project.clone();
    line.child(
        text("auto")
            .key("settings/colour/auto")
            .font(theme::CAPTION)
            .color(if pinned.is_none() { theme::bright() } else { theme::axis() })
            .ml(8.0)
            .cursor(Cursor::Pointer)
            .role("radio")
            .on_press(move |s: &mut State| s.color_project(&project, None)),
    )
}

/// The folders that came to a project one way, as a small tree.
fn group(p: &Project, kind: Kind, says: &str, here: &[&Folder], unfolded: bool) -> Option<El> {
    if here.is_empty() {
        return None;
    }
    let now = jiff::Timestamp::now().as_millisecond();
    // By path, parts compared whole, so a folder comes right before its own.
    let mut by_path: BTreeMap<Vec<&str>, &Folder> = here.iter().map(|f| (project_id::parts(&f.path).collect(), *f)).collect();
    let mut branches: Vec<Branch> = Vec::new();
    let mut hidden = 0;
    if kind == Kind::Inside {
        // Long-gone folders wait behind a word once there are more than a few.
        let gone = here.iter().filter(|f| !f.exists && f.path != p.project).count();
        // With the project's own folder gone, so is everything in it.
        if gone > 2 && !unfolded && p.exists {
            hidden = gone;
            by_path.retain(|_, f| f.exists || f.path == p.project);
        }
        branches.extend(by_path.values().map(|f| Branch { folder: f, tokens: f.tokens, last: f.last }));
    } else {
        // Elsewhere only the folders themselves matter, not what is in them.
        for f in by_path.values() {
            match branches.last_mut().filter(|b| f.path != b.folder.path && is_within(&f.path, &b.folder.path)) {
                Some(b) => {
                    b.tokens += f.tokens;
                    b.last = b.last.max(f.last);
                }
                None => branches.push(Branch { folder: f, tokens: f.tokens, last: f.last }),
            }
        }
    }
    let count = if branches.len() + hidden > 1 { (branches.len() + hidden).to_string() } else { String::new() };
    let mut out = col().key(format!("settings/group/{says}")).w_full().pt(20.0).child(
        row()
            .gap(8.0)
            .px(10.0)
            .pb(6.0)
            .child(text(says.to_string()).font(theme::CAPTION).color(theme::dim()))
            .child(text(count).font(theme::MONO).color(theme::axis())),
    );
    let listed: Vec<&str> = branches.iter().map(|b| b.folder.path.as_str()).collect();
    for b in &branches {
        out = out.child(folder_row(p, kind, b, &listed, now));
    }
    if hidden > 0 {
        let project = p.project.clone();
        out = out.child(
            link("settings/unfold".into(), format!("show {hidden} more that no longer exist"))
                .color(theme::dim())
                .px(10.0)
                .py(9.0)
                .on_press(move |s: &mut State| {
                    s.settings.unfolded.insert(project.clone());
                }),
        );
    }
    Some(out)
}

fn folder_row(p: &Project, kind: Kind, b: &Branch, listed: &[&str], now: i64) -> El {
    let f = b.folder;
    let key = format!("settings/folder/{}", f.path);
    let own = f.path == p.project;
    // Inside, a folder is named from the nearest one listed above it.
    let (name, depth) = if kind == Kind::Inside && !own {
        let above = |path: &&&str| f.path != **path && is_within(&f.path, path);
        let over = listed.iter().filter(above).max_by_key(|path| path.len()).copied().unwrap_or(&p.project);
        (f.path[over.len()..].trim_start_matches(std::path::is_separator).to_string(), listed.iter().filter(above).count().max(1))
    } else {
        (display_path(&f.path), 0)
    };
    let note = match (kind, &f.moved) {
        (Kind::Moved, Some((_, at))) => Some(format!("moved {}", date(*at))),
        _ if !f.exists && !own => Some("gone".into()),
        _ => None,
    };
    let mut what = row().min_w(0.0).items_center().gap(12.0).pl(18.0 * depth as f32).pr(12.0).child(
        text(name)
            .font(theme::MONO_SM)
            .color(if f.exists { Color::srgb(0xd6d6d6) } else { theme::dim() })
            .truncate_middle()
            .min_w(0.0),
    );
    if let Some(note) = note {
        what = what.child(text(note).font(theme::MONO_XS).color(theme::axis()).nowrap());
    }
    let mut line = line(key.clone(), &[GridTrack::new(0.0, 1.0), GridTrack::fixed(64.0), GridTrack::fixed(72.0), GridTrack::fixed(30.0)])
        .h(31.0)
        .child(what)
        .child(mono(format::tokens(b.tokens), if f.exists { theme::text() } else { Color::srgb(0xa8a8a8) }))
        .child(mono(when(b.last, now), theme::axis()));
    if !own && project_id::is_folder(&f.path) {
        let folder = f.path.clone();
        line = line.child(row().justify_end().child(cross(format!("{key}/separate"), "make it its own project".into()).on_press(move |s: &mut State| s.separate_folder(&folder))));
    }
    line
}

// ── ignored folders ─────────────────────────────────────────────────────

fn rules<'a>(s: &'a State, page: &FoldersPage) -> List<'a> {
    let ui = &s.settings;
    let open = ui.open_rule();
    List {
        tab: Tab::Projects,
        ui: &ui.projects,
        shows: shows(page),
        hint: "",
        heads: [""; 3],
        row_h: 46.0,
        waiting: None,
        items: page
            .rules
            .iter()
            .zip(&page.ignored)
            .enumerate()
            .map(|(i, (rule, covered))| Item {
                id: rule.clone(),
                name: rule.clone(),
                path: Some(if covered.is_empty() { "nothing there yet".into() } else { format!("{} ignored", plural(covered.len(), "folder", "folders")) }),
                color: plain(),
                solid: false,
                can_tick: false,
                dim: true,
                count: String::new(),
                when: String::new(),
                tokens: covered.iter().map(|&i| page.folders[i].tokens).sum(),
                current: open == Some(i),
            })
            .collect(),
    }
}

fn add_rule(s: &State) -> El {
    let ui = &s.settings;
    let (ground, input) = field(&ui.rule, "settings/rule", "~/a/folder", 34.0, true);
    let go = button("settings/ignore", None, "ignore folder").h(34.0).radius(17.0);
    let go = if ignore_rule(&ui.rule.text).is_ok() { go.on_press(|s: &mut State| s.ignore_folder()) } else { go.opacity(0.45).cursor(Cursor::Default) };
    row()
        .w_full()
        .gap(10.0)
        .child(ground.grow(1.0).min_w(0.0).child(input.on_edit(|s: &mut State| &mut s.settings.rule).on_submit(|s: &mut State, _: &mut Tx| s.ignore_folder())))
        .child(go)
}

fn rule(s: &State, page: &FoldersPage, frame: Frame) -> El {
    let Some(i) = s.settings.open_rule() else {
        return col().key("settings/rule-pane").child(title("nothing ignored"));
    };
    let now = jiff::Timestamp::now().as_millisecond();
    let covered: Vec<&Folder> = page.ignored[i].iter().map(|&i| &page.folders[i]).collect();
    let rule = page.rules[i].clone();
    let tokens: i64 = covered.iter().map(|f| f.tokens).sum();
    let mut pane = col().key("settings/rule-pane").child(title(&rule).key("settings/rule-pane/title")).child(sub(format!("{} tokens, counted as unknown", format::tokens(tokens))).key("settings/rule-pane/sub").mt(6.0)).child(
        row()
            .key("settings/rule-pane/acts")
            .mt(20.0)
            .child(button("settings/unignore", Some(Act::Show), "stop ignoring").on_press(move |s: &mut State| s.stop_ignoring(&rule))),
    );
    if !covered.is_empty() {
        pane = pane.child(
            row()
                .key("settings/covered/head")
                .gap(8.0)
                .mt(30.0)
                .mb(6.0)
                .child(text("folders it covers").font(theme::CAPTION).color(theme::dim()))
                .child(text(covered.len().to_string()).font(theme::MONO).color(theme::axis())),
        );
    }
    pane.child(lines("settings/covered", frame.pane).grow(1.0).pb(44.0).children(covered.iter().map(|f| {
        line(format!("settings/covered/{}", f.path), &[GridTrack::new(0.0, 1.0), GridTrack::fixed(64.0), GridTrack::fixed(72.0)])
            .h(31.0)
            .child(text(display_path(&f.path)).font(theme::MONO_SM).color(Color::srgb(0xc4c4c4)).truncate_middle().min_w(0.0).pr(12.0))
            .child(mono(format::tokens(f.tokens), theme::text()))
            .child(mono(when(f.last, now), theme::axis()))
    })))
}

// ── merging and suggestions ─────────────────────────────────────────────

fn merge(s: &State, page: &FoldersPage, paints: &Paints, frame: Frame) -> El {
    let ui = &s.settings;
    let kept = ui.kept();
    let picks: Vec<Pick> = ui
        .projects
        .picks
        .iter()
        .filter_map(|p| page.project(p))
        .map(|p| Pick { id: p.project.clone(), name: p.name.clone(), color: paints.of(p), tokens: p.tokens, kept: kept == Some(p.project.as_str()) })
        .collect();
    let into = kept.and_then(|k| page.project(k));
    let shown = row().items_center().fill(Color::WHITE.alpha(0.07)).child(
        text(into.map_or(String::new(), |p| p.name.clone()))
            .key("settings/merge/into")
            .font(theme::PANE_NAME)
            .color(lit(into.map_or(plain(), |p| paints.of(p))))
            .truncate()
            .min_w(0.0),
    );
    merge_pane("project", &picks, shown, into.is_some(), frame, |s, project| s.settings.keep = Some(project.to_string()), |s, tx| s.merge_projects(tx))
}

/// What waits for an answer. A move has already been followed, so it is news
/// to confirm rather than something suggested.
fn waiting(page: &FoldersPage) -> String {
    let n = page.offers.len();
    match page.offers.iter().filter(|o| o.why == Why::Moved).count() {
        0 => plural(n, "suggestion", "suggestions"),
        moved if moved == n => plural(n, "project moved", "projects moved"),
        _ => format!("{n} projects to check"),
    }
}

fn offers(page: &FoldersPage, paints: &Paints, frame: Frame) -> El {
    let rows = page.offers.iter().map(|o| {
        let (yes, no) = (o.clone(), o.clone());
        question(
            ask(page, paints, o),
            frame.pane,
            move |s, tx| s.answer_folder(yes.clone(), true, tx),
            move |s, tx| s.answer_folder(no.clone(), false, tx),
        )
    });
    offers_pane(&waiting(page), None, None, rows.collect(), frame.pane)
}

fn ask(page: &FoldersPage, paints: &Paints, o: &Offer) -> Question {
    let to = page.project(&o.to);
    let name = to.map_or_else(|| display_path(&o.to), |p| p.name.clone());
    let all = to.map_or(0, |p| p.tokens);
    // A moved folder's calls are already in the project's; the rest aren't.
    let moved = o.why == Why::Moved;
    let old: i64 = if moved {
        page.folders.iter().filter(|f| f.project == o.to && is_within(&f.path, &o.from)).map(|f| f.tokens).sum()
    } else {
        page.project(&o.from).map_or(0, |p| p.tokens)
    };
    let used = date(o.at);
    let (says, because, labels) = match o.why {
        Why::Moved => (format!("{name} moved on {used}"), "both folders already count as one project".to_string(), ["was", "now"]),
        Why::SameName => (format!("is this an old {name}?"), format!("same name, and its folder is gone · last used {used}"), ["gone", "now"]),
        Why::Inside => (format!("was this part of {name}?"), format!("it was inside that folder, and is gone · last used {used}"), ["gone", "now"]),
        Why::Subfolder => (format!("is this part of {name}?"), format!("its folder is inside that one · last used {used}"), ["in", "now"]),
    };
    let from = display_path(&o.from);
    let (yes, no) = if moved {
        (("keep together", "nothing changes, and it won't ask again".to_string()), ("split apart", format!("{from} becomes its own project")))
    } else {
        (("merge them", format!("{from} counts as {name}")), ("keep apart", "nothing changes, and it won't ask again".to_string()))
    };
    Question {
        key: format!("settings/offer/{}", o.from),
        says,
        because,
        sides: [
            Side { label: labels[0], path: from, tokens: old },
            Side { label: labels[1], path: display_path(&o.to), tokens: if moved { all - old } else { all } },
        ],
        color: paints.named(&o.to),
        name,
        yes,
        no,
    }
}
