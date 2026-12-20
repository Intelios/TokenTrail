//! How long each page's queries take on a real database.
//!
//! ```bash
//! cargo run --release -p tokentrail-core --example page_timings -- <database>
//! ```
//!
//! Opening runs `Store::open`, which migrates, so point it at a copy when
//! timing an older layout. Each query runs once cold, then five more times;
//! the table shows the cold run and the warm median.

use std::path::Path;
use std::time::Instant;

use tt_core::aggregate as agg;
use tt_core::pages::activity::activity_page;
use tt_core::pages::character_card::character_card;
use tt_core::pages::compare::{compare_page, Spend};
use tt_core::pages::families::families_page;
use tt_core::pages::family_card::family_card;
use tt_core::pages::model_card::model_card;
use tt_core::pages::model_names::names_page;
use tt_core::pages::models::models_page;
use tt_core::pages::project_card::project_card;
use tt_core::pages::project_folders::folders_page;
use tt_core::pages::projects::projects_page;
use tt_core::pages::sources::sources_page;
use tt_core::pages::trends::trends_page;
use tt_core::pages::wackchatter::{wackchatter_library, wackchatter_range};
use tt_core::pages::wackcode::{wackcode_calls, wackcode_page};
use tt_core::pages::overview::{overview_page, Range};
use tt_core::store::Store;

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: page_timings <database>");
        std::process::exit(2);
    };
    let t = Instant::now();
    let store = Store::open(Path::new(&path)).unwrap_or_else(|e| panic!("open {path}: {e}"));
    println!("{:<28} {:>9.1} ms", "open", t.elapsed().as_secs_f64() * 1e3);

    let model = agg::by_model(&store, 0).ok().and_then(|r| r.into_iter().next()).map(|r| r.model);
    let project = agg::by_project(&store, 0).ok().and_then(|r| r.into_iter().next()).map(|r| r.project);
    let family = agg::family_stats(&store, 0).ok().and_then(|r| r.into_iter().next()).map(|r| r.family);
    println!("{:<28} {:>9} {:>9}", "query", "cold ms", "warm ms");

    for range in Range::ALL {
        time(&format!("overview_page {}", range.label()), || overview_page(&store, range).map(|_| ()));
    }
    for range in [Range::D7, Range::D30, Range::D90, Range::All] {
        time(&format!("models_page {}", range.label()), || models_page(&store, range).map(|_| ()));
    }
    if let Some(m) = &model {
        for range in [Range::D7, Range::D30, Range::D90, Range::All] {
            time(&format!("model_card top {}", range.label()), || model_card(&store, m, range).map(|_| ()));
        }
    }
    for range in [Range::D7, Range::D30, Range::D90, Range::All] {
        time(&format!("projects_page {}", range.label()), || projects_page(&store, range).map(|_| ()));
    }
    for range in [Range::D30, Range::D90, Range::Y1, Range::All] {
        time(&format!("trends_page {}", range.label()), || trends_page(&store, range).map(|_| ()));
    }
    time("activity_page", || activity_page(&store).map(|_| ()));
    time("names_page", || names_page(&store).map(|_| ()));
    time("folders_page", || folders_page(&store).map(|_| ()));
    let home = tt_core::project_id::home_dir();
    time("sources_page", || sources_page(&store, &home, true).map(|_| ()));
    for range in [Range::D7, Range::D30, Range::D90, Range::All] {
        time(&format!("wackcode_page {}", range.label()), || wackcode_page(&store, range).map(|_| ()));
    }
    if let Ok(page) = wackcode_page(&store, Range::All) {
        if let Some(chat) = page.chat_rows.first() {
            time("wackcode_calls first", || wackcode_calls(&store, &chat.session_id).map(|_| ()));
        }
    }
    // These read the WackChatter library on this machine as well as the copy.
    time("wackchatter_library", || wackchatter_library(&home).map(|_| ()));
    for range in [Range::D7, Range::D30, Range::D90, Range::All] {
        time(&format!("wackchatter_range {}", range.label()), || wackchatter_range(&store, &home, range).map(|_| ()));
    }
    if let Some(c) = wackchatter_library(&home).ok().and_then(|l| l.top_character) {
        for range in [Range::D7, Range::All] {
            time(&format!("character_card top {}", range.label()), || character_card(&store, &home, &c, range).map(|_| ()));
        }
    }
    if let Ok(catalog) = agg::measured_model_catalog(&store) {
        if catalog.len() >= 2 {
            let (a, b) = (&catalog[0].model, &catalog[1].model);
            for range in [Range::D7, Range::D30, Range::D90, Range::All] {
                time(&format!("compare_page {}", range.label()), || {
                    compare_page(&store, Some(a), Some(b), range, Spend::Ten).map(|_| ())
                });
            }
        }
    }
    if let Some(p) = &project {
        for range in [Range::D7, Range::D30, Range::D90, Range::All] {
            time(&format!("project_card top {}", range.label()), || project_card(&store, p, range).map(|_| ()));
        }
    }
    for range in [Range::D30, Range::All] {
        time(&format!("project_card unknown {}", range.label()), || project_card(&store, "unknown", range).map(|_| ()));
    }
    for range in [Range::D7, Range::D30, Range::D90, Range::All] {
        time(&format!("families_page {}", range.label()), || families_page(&store, range).map(|_| ()));
    }
    if let Some(f) = &family {
        for range in [Range::D7, Range::D30, Range::D90, Range::All] {
            time(&format!("family_card top {}", range.label()), || family_card(&store, f, range).map(|_| ()));
        }
    }
    time("overview", || agg::overview(&store).map(|_| ()));
    time("daily all", || agg::daily(&store, 0).map(|_| ()));
    time("by_model all", || agg::by_model(&store, 0).map(|_| ()));
    time("daily_by_model all", || agg::daily_by_model(&store, 0).map(|_| ()));
    time("by_project all", || agg::by_project(&store, 0).map(|_| ()));
    time("family_stats all", || agg::family_stats(&store, 0).map(|_| ()));
    time("hourly", || agg::hourly(&store).map(|_| ()));
    time("peak_days all", || agg::peak_days(&store, 0).map(|_| ()));
    time("leaderboard_events all", || agg::leaderboard_events(&store, 0).map(|_| ()));
    time("wackcode_detail all", || agg::wackcode_detail(&store, 0).map(|_| ()));
    time("model_stats all", || agg::model_stats(&store, 0).map(|_| ()));
    time("model_stats 30d", || agg::model_stats(&store, 30).map(|_| ()));
    time("daily_by_model 90d", || agg::daily_by_model(&store, 90).map(|_| ()));
    time("leaderboard_events 30d", || agg::leaderboard_events(&store, 30).map(|_| ()));
    time("active_days all", || agg::active_days_for_range(&store, 0).map(|_| ()));
    if let Some(m) = &model {
        time("model_detail top all", || agg::model_detail(&store, m, 0).map(|_| ()));
        time("model_detail top 30d", || agg::model_detail(&store, m, 30).map(|_| ()));
        time("model_achievements top", || agg::model_achievements(&store, m).map(|_| ()));
        time("model_big6 top", || agg::model_big6(&store, m).map(|_| ()));
    }
    if let Some(f) = &family {
        time("family_detail top all", || agg::family_detail(&store, f, 0).map(|_| ()));
    }
    if let Some(p) = &project {
        time("project_detail top all", || agg::project_detail(&store, p, 0).map(|_| ()));
    }
}

fn time<E: std::fmt::Display>(name: &str, mut f: impl FnMut() -> Result<(), E>) {
    let mut run = || {
        let t = Instant::now();
        if let Err(e) = f() {
            eprintln!("{name}: {e}");
        }
        t.elapsed().as_secs_f64() * 1e3
    };
    let cold = run();
    let mut warm: Vec<f64> = (0..5).map(|_| run()).collect();
    warm.sort_by(f64::total_cmp);
    println!("{name:<28} {cold:>9.1} {:>9.1}", warm[2]);
}
