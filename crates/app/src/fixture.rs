//! A deterministic overview for headless snapshots (`--scene`), so visual
//! checks never depend on the machine's real history.

use tt_core::pages::overview::{overview_page, Busiest, DayPoint, ModelShare, OverviewPage, Range, SourceShare};
use tt_core::store::Store;
use tt_core::tt1_import;

/// The development database's real overview, for a headless look at real data
/// (`--scene live`), or the one `TOKENTRAIL_DB` names. Opening migrates an
/// older layout, so point `TOKENTRAIL_DB` at a copy to look at one untouched.
/// `None` until the app has run once and made that database.
pub fn live(range: Range) -> Option<OverviewPage> {
    let path = match std::env::var_os("TOKENTRAIL_DB") {
        Some(p) => std::path::PathBuf::from(p),
        None => tt1_import::tt2_db_path(&tt1_import::data_dir()?, true),
    };
    if !path.is_file() {
        return None;
    }
    let store = Store::open(&path).ok()?;
    overview_page(&store, range).ok()
}

pub fn overview(range: Range) -> OverviewPage {
    let n = match range {
        Range::D7 => 8,
        Range::D30 => 31,
        Range::D90 => 91,
        Range::Y1 | Range::All => 150,
    };
    let sources = ["claude_code", "codex", "wackcode", "zcode", "antigravity"];
    let weights = [1.0, 0.55, 0.35, 0.22, 0.12];
    let mut days = Vec::with_capacity(n);
    let mut per_source = vec![0i64; sources.len()];
    for i in 0..n {
        let t = i as f64;
        let date = jiff::civil::date(2026, 7, 20)
            .checked_add(jiff::Span::new().days(i as i64 + (150 - n as i64)))
            .unwrap();
        let weekend = matches!(date.weekday(), jiff::civil::Weekday::Saturday | jiff::civil::Weekday::Sunday);
        let by_source: Vec<i64> = weights
            .iter()
            .enumerate()
            .map(|(k, w)| {
                let wave = 0.55 + 0.45 * ((t * 0.21 + k as f64 * 1.7).sin() * 0.6 + (t * 0.057 + k as f64).cos() * 0.4);
                let ramp = 0.4 + 0.6 * (t / n as f64);
                let quiet = if weekend { 0.45 } else { 1.0 };
                (9.0e6 * w * wave.max(0.05) * ramp * quiet) as i64
            })
            .collect();
        for (k, v) in by_source.iter().enumerate() {
            per_source[k] += v;
        }
        days.push(DayPoint { date: date.to_string(), total: by_source.iter().sum(), by_source });
    }
    let total: i64 = per_source.iter().sum();
    let share = |v: i64| v as f64 / total as f64;
    let models = [
        ("claude-opus-5", "Claude", 0.38),
        ("gpt-6.2-sol", "GPT", 0.21),
        ("claude-sonnet-5", "Claude", 0.14),
        ("gemini-3.7-pro", "Gemini", 0.09),
        ("glm-5.3", "GLM", 0.05),
    ];
    let mut work = [[0i64; 24]; 7];
    for (d, row) in work.iter_mut().enumerate() {
        for (h, cell) in row.iter_mut().enumerate() {
            let evening = (-((h as f64 - 21.5).powi(2)) / 6.0).exp();
            let afternoon = 0.55 * (-((h as f64 - 14.0).powi(2)) / 8.0).exp();
            let weekend = if d >= 5 { 0.5 } else { 1.0 };
            *cell = ((evening + afternoon) * weekend * 4.0e7) as i64;
        }
    }
    OverviewPage {
        range,
        total_tokens: total,
        cost_usd: Some(total as f64 * 2.1e-6),
        requests: total / 21_000,
        cache_served: 0.68,
        current_streak: 23,
        sources: sources
            .iter()
            .zip(&per_source)
            .map(|(s, v)| SourceShare { source: s.to_string(), tokens: *v, share: share(*v) })
            .collect(),
        days,
        top_models: models
            .iter()
            .map(|(m, f, sh)| ModelShare {
                model: m.to_string(),
                family: f,
                tokens: (total as f64 * sh) as i64,
                share: *sh,
            })
            .collect(),
        work,
        busiest: Some(Busiest { start_hour: 21, hours: 3, weekend: false }),
    }
}
