//! What a change to prices does to a real history: every model whose cost
//! moves, and by how much.
//!
//! ```bash
//! cargo run --release -p tokentrail-core --example price_audit -- <copied database>
//! cargo run --release -p tokentrail-core --example price_audit -- <copied database> --feed catalog.json
//! ```
//!
//! It prices the database it is given again, so point it at a copy. `--feed`
//! first takes in a copy of models.dev's list (`https://models.dev/catalog.json`),
//! as the app would on fetching it. Run it before and after changing
//! `pricing.json`, the rules in `pricing.rs` or the WackCore pin: a model that
//! moves should be one the change meant to move.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use tt_core::pricing::By;
use tt_core::store::Store;

type Costs = BTreeMap<String, (i64, i64, f64)>;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (path, feed) = match args.as_slice() {
        [path] => (path, None),
        [path, flag, feed] if flag == "--feed" => (path, Some(feed)),
        _ => {
            eprintln!("usage: price_audit <copied database> [--feed catalog.json]");
            std::process::exit(2);
        }
    };
    let store = Store::open(Path::new(path)).unwrap_or_else(|e| panic!("open {path}: {e}"));
    let before = costs(&store);
    let t = Instant::now();
    let n = match feed {
        Some(feed) => {
            let body = std::fs::read(feed).unwrap_or_else(|e| panic!("read {feed}: {e}"));
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
            let list = tt_core::prices::read(&body, now).unwrap_or_else(|e| panic!("{e}"));
            store.take_prices(list, None).expect("take prices")
        }
        None => store.reprice_all().expect("reprice"),
    };
    println!("{n} calls repriced in {:.0} ms\n", t.elapsed().as_secs_f64() * 1e3);
    let after = costs(&store);
    let pricing = store.pricing();

    println!("{:<38} {:>7} {:>10} {:>10} {:>9}  priced by", "model", "calls", "before", "after", "change");
    let mut moved: Vec<_> = after.iter().map(|(m, a)| (m, a, before[m])).filter(|(_, a, b)| a.1 != b.1 || (a.2 - b.2).abs() > 0.000_5).collect();
    moved.sort_by(|x, y| (y.1.2 - y.2.2).abs().total_cmp(&(x.1.2 - x.2.2).abs()));
    for (model, (calls, _, now), (_, _, was)) in moved {
        let by = match pricing.quote(model) {
            Some(q) => format!(
                "{}{} {}/{}",
                if q.by == By::File { "pricing.json" } else { "models.dev" },
                if q.exact { "" } else { " (closest name)" },
                q.now().rates.input,
                q.now().rates.output
            ),
            None => "what it is shown as".into(),
        };
        println!("{model:<38} {calls:>7} {was:>10.2} {now:>10.2} {:>+9.2}  {by}", now - was);
    }
    let total = |c: &Costs| c.values().map(|v| v.2).sum::<f64>();
    println!("\n{:<38} {:>7} {:>10.2} {:>10.2} {:>+9.2}", "all", "", total(&before), total(&after), total(&after) - total(&before));
    let unpriced: Vec<String> = after.iter().filter(|(_, v)| v.1 == 0).map(|(m, v)| format!("{m} ({})", v.0)).collect();
    println!("\nno price: {}", unpriced.join(", "));
}

/// Each recorded model's measured calls, how many are priced, and what they cost.
fn costs(store: &Store) -> Costs {
    let conn = store.read_conn();
    let mut stmt = conn
        .prepare("SELECT COALESCE(model, 'unknown'), COUNT(*), COUNT(cost_usd), TOTAL(cost_usd) FROM usage_event WHERE estimated = 0 GROUP BY 1")
        .expect("read costs");
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))).expect("read costs");
    rows.collect::<Result<_, _>>().expect("read costs")
}
