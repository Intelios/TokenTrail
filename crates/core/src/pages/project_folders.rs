//! Settings' projects: every project with the folders that count under it,
//! the folders each ignore rule covers, and what TokenTrail suggests.
//!
//! Like `model_names`, the snapshot can make a change itself
//! (`FoldersPage::with`) so the page answers in the click's frame. Grouping
//! really depends on the disk (repositories, worktrees, what still exists),
//! which only the store may look at, so this is the same answer in the
//! ordinary cases and a close one otherwise; the next snapshot settles it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use rusqlite::OptionalExtension;

use crate::aggregate::{self, DbResult};
use crate::pages::{project_names, ProjectPaint};
use crate::project_id::{self, is_within};
use crate::rollup::RollupCache;
use crate::store::Store;

/// How long a project that followed its folder is offered for a second look.
const MOVED_FOR_MS: i64 = 30 * 86_400_000;

/// Why a folder is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// It was moved here on its own, by its repository: keep that, or not?
    Moved,
    /// Its folder is gone and a live project has the same name.
    SameName,
    /// Its folder is gone and lay inside a live project.
    Inside,
    /// It lies inside a live project that isn't a repository.
    Subfolder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub from: String,
    pub to: String,
    pub why: Why,
    /// When it moved, or was last used (epoch ms).
    pub at: i64,
}

/// What the user can do to folders. Projects go by their folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderChange {
    Merge { projects: Vec<String>, into: String },
    /// Make a folder, with what lies beneath it, a project of its own.
    Separate { folder: String },
    /// Let a project kept apart group on its own again.
    Regroup { project: String },
    Pin { project: String, color: Option<String> },
    Ignore { folder: String },
    Unignore { rule: String },
    Answer { offer: Offer, yes: bool },
}

/// The ignore rule a typed folder means: that folder and all beneath it. Home
/// itself only ever means home (`~`), never everything in it.
pub fn ignore_rule(typed: &str) -> Result<String, String> {
    let folder = typed.trim();
    let bare = project_id::trim_end(folder);
    let home = project_id::home_dir().to_string_lossy().to_string();
    if bare == "~" || (!home.is_empty() && bare == home) {
        return Ok("~".into());
    }
    if bare.starts_with("~/") {
        return Ok(format!("{bare}/"));
    }
    if !project_id::is_folder(bare) {
        return Err("enter a folder path, like ~/a/folder".into());
    }
    Ok(format!("{bare}{}", std::path::MAIN_SEPARATOR))
}

/// How a folder came to count under its project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Inside,
    Worktree,
    /// Where the project used to be.
    Moved,
    Merged,
}

/// One folder calls were made from.
#[derive(Debug, Clone, PartialEq)]
pub struct Folder {
    pub path: String,
    /// The project it counts under (a folder, or `unknown`).
    pub project: String,
    pub worktree: bool,
    /// The project this folder moved to, and when.
    pub moved: Option<(String, i64)>,
    pub exists: bool,
    pub tokens: i64,
    pub calls: i64,
    pub last: i64,
}

impl Folder {
    pub fn kind(&self) -> Kind {
        if is_within(&self.path, &self.project) {
            Kind::Inside
        } else if self.moved.as_ref().is_some_and(|(to, _)| *to == self.project) {
            Kind::Moved
        } else if self.worktree {
            Kind::Worktree
        } else {
            Kind::Merged
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    /// Its folder, or the name of something that isn't one (`WackChatter · Lyra`).
    pub project: String,
    pub name: String,
    pub exists: bool,
    pub remote: Option<String>,
    /// Kept apart from where it would group on its own.
    pub apart: bool,
    pub paint: ProjectPaint,
    /// Into `FoldersPage::folders`, most tokens first.
    pub folders: Vec<usize>,
    pub tokens: i64,
    pub last: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FoldersPage {
    pub folders: Vec<Folder>,
    /// Pinned colours by project.
    pub pins: BTreeMap<String, String>,
    /// Folders kept apart from where they would group on their own.
    pub apart: BTreeSet<String>,
    pub remotes: BTreeMap<String, String>,
    /// Projects whose own folder is no longer there.
    pub gone: BTreeSet<String>,
    /// Ignore rules, newest first.
    pub rules: Vec<String>,
    pub offers: Vec<Offer>,
    /// Most tokens first; without `unknown`.
    pub projects: Vec<Project>,
    /// The folders each rule covers, by its place in `rules`.
    pub ignored: Vec<Vec<usize>>,
    /// The pinned colours in use, for the palette (see `ProjectPaint`).
    pub colors: Vec<String>,
}

impl FoldersPage {
    pub fn project(&self, project: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.project == project)
    }

    /// Work out the projects and the ignored folders from the rest.
    pub fn arrange(mut self) -> Self {
        let mut by_project: HashMap<&str, Project> = HashMap::new();
        for (i, f) in self.folders.iter().enumerate().filter(|(_, f)| f.project != "unknown") {
            let p = by_project.entry(f.project.as_str()).or_insert_with(|| Project {
                name: String::new(),
                exists: !self.gone.contains(&f.project),
                remote: self.remotes.get(&f.project).cloned(),
                apart: self.apart.contains(&f.project),
                paint: ProjectPaint { pin: self.pins.get(&f.project).cloned(), slot: None },
                folders: Vec::new(),
                tokens: 0,
                last: 0,
                project: f.project.clone(),
            });
            p.folders.push(i);
            p.tokens += f.tokens;
            p.last = p.last.max(f.last);
        }
        let mut projects: Vec<Project> = by_project.into_values().collect();
        projects.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.project.cmp(&b.project)));
        let names = project_names(&projects.iter().map(|p| p.project.clone()).collect::<Vec<_>>());
        let mut slot = 0;
        for (p, name) in projects.iter_mut().zip(names) {
            p.name = name;
            p.folders.sort_by_key(|&i| std::cmp::Reverse(self.folders[i].tokens));
            if p.paint.pin.is_none() {
                p.paint.slot = Some(slot);
                slot += 1;
            }
        }
        self.colors = projects.iter().filter_map(|p| p.paint.pin.as_ref()).map(|c| c.to_lowercase()).collect();
        self.colors.sort();
        self.colors.dedup();
        self.projects = projects;

        let home = project_id::home_dir();
        self.ignored = vec![Vec::new(); self.rules.len()];
        for (i, f) in self.folders.iter().enumerate().filter(|(_, f)| f.project == "unknown") {
            let covers = |rule: &String| project_id::ignore_matches(std::slice::from_ref(rule), &f.path, &home);
            if let Some(rule) = self.rules.iter().position(covers) {
                self.ignored[rule].push(i);
            }
        }
        for covered in &mut self.ignored {
            covered.sort_by_key(|&i| std::cmp::Reverse(self.folders[i].tokens));
        }
        self
    }

    /// The page after `change`, as near as it can tell without the disk.
    pub fn with(&self, change: &FolderChange) -> Result<Self, String> {
        let mut page = self.clone();
        match change {
            FolderChange::Merge { projects, into } => page.merge(projects, into),
            FolderChange::Separate { folder } => page.separate(folder),
            FolderChange::Regroup { project } => {
                page.apart.remove(project);
            }
            FolderChange::Pin { project, color } => {
                page.pins.remove(project);
                if let Some(color) = color {
                    page.pins.insert(project.clone(), color.to_lowercase());
                }
            }
            FolderChange::Ignore { folder } => {
                let rule = ignore_rule(folder)?;
                let home = project_id::home_dir();
                page.rules.retain(|r| *r != rule);
                page.rules.insert(0, rule.clone());
                let rule = [rule];
                for f in page.folders.iter_mut().filter(|f| project_id::ignore_matches(&rule, &f.path, &home)) {
                    f.project = "unknown".into();
                }
            }
            FolderChange::Unignore { rule } => page.rules.retain(|r| r != rule),
            FolderChange::Answer { offer, yes } => {
                page.offers.retain(|o| o != offer);
                match (offer.why, yes) {
                    (Why::Moved, true) => {}
                    (Why::Moved, false) => page.separate(&offer.from),
                    (_, true) => page.merge(std::slice::from_ref(&offer.from), &offer.to),
                    (_, false) => {
                        page.apart.insert(offer.from.clone());
                    }
                }
            }
        }
        Ok(page.arrange())
    }

    fn merge(&mut self, projects: &[String], into: &str) {
        for f in self.folders.iter_mut().filter(|f| projects.contains(&f.project)) {
            f.project = into.to_string();
        }
        let pin = projects.iter().filter(|p| *p != into).filter_map(|p| self.pins.remove(p)).next();
        if let (Some(pin), false) = (pin, self.pins.contains_key(into)) {
            self.pins.insert(into.to_string(), pin);
        }
        for p in projects.iter().filter(|p| *p != into) {
            self.apart.remove(p);
        }
        self.offers.retain(|o| !projects.contains(&o.from));
    }

    fn separate(&mut self, folder: &str) {
        let Some(from) = self.folders.iter().find(|f| is_within(&f.path, folder)).map(|f| f.project.clone()) else { return };
        for f in self.folders.iter_mut().filter(|f| f.project == from && is_within(&f.path, folder)) {
            f.project = folder.to_string();
            if f.path == folder && !f.exists {
                self.gone.insert(folder.to_string());
            }
        }
        self.apart.insert(folder.to_string());
    }
}

pub fn folders_page(store: &Store) -> DbResult<FoldersPage> {
    let mut page = FoldersPage::default();
    // Automatic moves still standing: from here, to there, when.
    let moves: Vec<(String, String, i64)> = store
        .get_project_auto_links(200)?
        .into_iter()
        .filter(|l| !l.undone)
        .filter_map(|l| Some((l.from_canonical?, l.to_canonical, l.ts)))
        .filter(|(from, to, _)| from != to)
        .collect();
    let cache = RollupCache::get(store)?;
    let mut raw_proj_agg: HashMap<(u16, u16), (i64, i64, i64)> = HashMap::new();
    cache.window(store, None)?.for_each_visible(|r| {
        if r.raw_project == 0 {
            return;
        }
        let raw = cache.raw_projects[r.raw_project as usize].as_str();
        if raw.is_empty() || raw == "unknown" {
            return;
        }
        let e = raw_proj_agg.entry((r.raw_project, r.project)).or_insert((0, 0, r.max_ts));
        e.0 += r.tokens();
        e.1 += r.n as i64;
        e.2 = e.2.max(r.max_ts);
    });
    {
        // Two spellings of one folder (a `file://` one, say) are one row.
        let mut folders: BTreeMap<(String, String), Folder> = BTreeMap::new();
        for ((raw_id, proj_id), (tokens, calls, last)) in raw_proj_agg {
            let raw = &cache.raw_projects[raw_id as usize];
            let project = cache.projects[proj_id as usize].clone();
            let path = project_id::normalize_project_path(raw);
            let f = folders.entry((path.clone(), project.clone())).or_insert_with(|| {
                let exists = !project_id::is_folder(&path) || Path::new(&path).is_dir();
                let parts = || project_id::parts(&path);
                let worktree = !is_within(&path, &project)
                    && if exists {
                        project_id::inspect(&path).worktree
                    } else {
                        parts().any(|part| part == "worktrees" || part == ".worktrees")
                    };
                let moved = moves
                    .iter()
                    .find(|(from, to, _)| *to == project && is_within(&path, from))
                    .map(|(_, to, ts)| (to.clone(), *ts));
                Folder { path, project, worktree, moved, exists, tokens: 0, calls: 0, last: 0 }
            });
            f.tokens += tokens;
            f.calls += calls;
            f.last = f.last.max(last);
        }
        page.folders = folders.into_values().collect();
        let canonicals: BTreeSet<&str> = page.folders.iter().map(|f| f.project.as_str()).collect();
        page.gone = canonicals
            .into_iter()
            .filter(|p| project_id::is_folder(p) && !Path::new(p).is_dir())
            .map(String::from)
            .collect();
        let conn = store.read_conn();
        page.apart = conn
            .prepare_cached("SELECT alias FROM project_alias WHERE alias = canonical")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        page.remotes = conn
            .prepare_cached("SELECT canonical, value FROM project_identity WHERE kind = 'remote' ORDER BY seen_ts")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        page.rules = conn
            .prepare_cached("SELECT prefix FROM project_ignore ORDER BY builtin, rowid DESC")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut kept = conn.prepare_cached("SELECT 1 FROM suggestion_refused WHERE kind = 'moved' AND name = ?1 AND target = ?2")?;
        let since = aggregate::now_ms() - MOVED_FOR_MS;
        for (from, to, at) in moves.iter().filter(|m| m.2 >= since) {
            let here = page.folders.iter().any(|f| f.project == *to && is_within(&f.path, from));
            let seen = page.offers.iter().any(|o| o.from == *from && o.to == *to);
            let answered = kept.query_row([from, to], |_| Ok(())).optional()?.is_some();
            if here && !seen && !answered {
                page.offers.push(Offer { from: from.clone(), to: to.clone(), why: Why::Moved, at: *at });
            }
        }
    }
    page.pins = store.get_project_colors()?.into_iter().map(|c| (c.project, c.color)).collect();
    page.offers.extend(aggregate::project_suggestions(store)?.into_iter().map(|s| Offer {
        why: match s.reason.as_str() {
            "same_name" => Why::SameName,
            "inside" => Why::Inside,
            _ => Why::Subfolder,
        },
        at: s.from_last_ts.unwrap_or(0),
        from: s.from,
        to: s.to,
    }));
    Ok(page.arrange())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Source, UsageEvent};

    const T0: i64 = 1_790_000_000_000;

    fn event(id: &str, project: &str, input: i64) -> UsageEvent {
        UsageEvent {
            source: Source::ClaudeCode,
            source_event_id: id.into(),
            ts: T0 + input,
            session_id: None,
            project: Some(project.into()),
            provider: None,
            provider_name: None,
            model: Some("claude-opus-5-5".into()),
            input_tokens: input,
            output_tokens: 0,
            reasoning_tokens: None,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent: false,
            estimated: false,
            purpose: None,
            outcome: None,
            workspace: None,
            subagent_id: None,
            mode: None,
        }
    }

    fn store() -> Store {
        let store = Store::open(Path::new(":memory:")).unwrap();
        store
            .insert_events(&[
                event("1", "/w/app", 1000),
                event("2", "/w/app/src", 300),
                event("3", "/w/app/src/ui", 20),
                event("4", "/w/app-old", 60),
                event("5", "/w/app-old/docs", 5),
                event("6", "/w/tool", 400),
                event("7", "/scratch/a", 7),
            ])
            .unwrap();
        let folder = |a: &str, b: &str| store.merge_projects(&[a.into(), b.into()], b).unwrap();
        folder("/w/app/src", "/w/app");
        folder("/w/app/src/ui", "/w/app");
        store.ensure_project_aliases().unwrap();
        store
    }

    /// What a project is made of: its folder, tokens, and folders by kind.
    type Shape = (String, i64, Vec<(String, Kind)>);

    fn shape(page: &FoldersPage) -> Vec<Shape> {
        page.projects
            .iter()
            .map(|p| {
                let mut f: Vec<_> = p.folders.iter().map(|&i| (page.folders[i].path.clone(), page.folders[i].kind())).collect();
                f.sort();
                (p.project.clone(), p.tokens, f)
            })
            .collect()
    }

    /// The page's own answer to a change groups folders as the store then does.
    fn check(store: &Store, page: &FoldersPage, change: FolderChange) -> FoldersPage {
        let shown = page.with(&change).unwrap();
        store.change_folders(&change).unwrap();
        let stored = folders_page(store).unwrap();
        assert_eq!(shape(&shown), shape(&stored), "{change:?}");
        assert_eq!(shown.rules, stored.rules, "{change:?}");
        assert_eq!(shown.ignored, stored.ignored, "{change:?}");
        assert_eq!(shown.colors, stored.colors, "{change:?}");
        stored
    }

    #[test]
    fn every_change_shows_at_once_how_the_store_will_group() {
        let store = store();
        let page = folders_page(&store).unwrap();
        assert_eq!(page.projects[0].project, "/w/app");
        assert_eq!((page.projects[0].tokens, page.projects[0].folders.len()), (1320, 3));
        assert!(!page.projects[0].exists && page.projects[0].name == "app");

        let pin = |color: Option<&str>| FolderChange::Pin { project: "/w/app-old".into(), color: color.map(String::from) };
        let page = check(&store, &page, pin(Some("#FF1F6F")));
        assert_eq!(page.project("/w/app-old").unwrap().paint.pin.as_deref(), Some("#ff1f6f"));

        // The absorbed project's pin goes along, as its folders do.
        let merge = FolderChange::Merge { projects: vec!["/w/app-old".into(), "/w/app-old/docs".into(), "/w/app".into()], into: "/w/app".into() };
        let page = check(&store, &page, merge);
        let app = page.project("/w/app").unwrap();
        assert_eq!((app.tokens, app.paint.pin.as_deref()), (1385, Some("#ff1f6f")));
        assert_eq!(page.folders.iter().filter(|f| f.kind() == Kind::Merged).count(), 2);

        // A folder leaves with what is beneath it, and stays out.
        let page = check(&store, &page, FolderChange::Separate { folder: "/w/app/src".into() });
        let src = page.project("/w/app/src").unwrap();
        assert_eq!((src.tokens, src.folders.len(), src.apart), (320, 2, true));
        store.ensure_project_aliases().unwrap();
        assert_eq!(shape(&folders_page(&store).unwrap()), shape(&page));

        let page = check(&store, &page, FolderChange::Ignore { folder: "/scratch".into() });
        assert_eq!(page.rules[0], "/scratch/");
        assert_eq!(page.ignored[0].iter().map(|&i| page.folders[i].path.as_str()).collect::<Vec<_>>(), ["/scratch/a"]);
        assert!(page.project("/scratch/a").is_none());
        store.change_folders(&FolderChange::Unignore { rule: "/scratch/".into() }).unwrap();
        assert!(folders_page(&store).unwrap().project("/scratch/a").is_some());
    }

    #[test]
    fn regrouping_lets_go_of_what_was_kept_apart_and_undo_puts_it_back() {
        let store = store();
        store.separate_folder("/w/app/src").unwrap();
        store.merge_projects(&["/w/tool".into(), "/w/app/src".into()], "/w/app/src").unwrap();
        let before = shape(&folders_page(&store).unwrap());
        let settings = store.settings().unwrap();
        store.change_folders(&FolderChange::Regroup { project: "/w/app/src".into() }).unwrap();
        let undo = store.changed_since(&settings).unwrap();
        // No repository above it: each folder stands alone again, and what
        // was merged into it stays with it.
        let page = folders_page(&store).unwrap();
        assert!(!page.project("/w/app/src").unwrap().apart);
        assert_eq!(page.project("/w/app/src").unwrap().tokens, 700);
        store.undo(&undo).unwrap();
        assert_eq!(shape(&folders_page(&store).unwrap()), before);
    }

    #[test]
    fn a_typed_folder_means_everything_beneath_it_except_home() {
        assert_eq!(ignore_rule(" ~/a/folder ").unwrap(), "~/a/folder/");
        assert_eq!(ignore_rule("/tmp/x//").unwrap(), "/tmp/x/");
        assert_eq!(ignore_rule("~/").unwrap(), "~");
        assert!(ignore_rule("/").is_err() && ignore_rule("").is_err() && ignore_rule("folder").is_err());
    }
}
