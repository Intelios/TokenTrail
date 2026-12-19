//! Keeping models.dev's price list current.

use wackcore_catalog::{prices, AppIdentity};

use crate::pricing::Prices;

/// Who asks: models.dev sees this and nothing else about the user.
fn app() -> AppIdentity {
    AppIdentity::new("TokenTrail", env!("CARGO_PKG_VERSION"))
}

/// The prices in models.dev's feed, read at `now` (epoch ms).
pub fn read(feed: &[u8], now: u64) -> Result<Prices, String> {
    prices::import(&app(), feed, now)
}

/// The list to price by: the last one fetched, or the one this build came with
/// if that is newer (or the only one). The newer one knows today's prices, the
/// older one what they were.
pub fn current(fetched: Option<Prices>) -> Prices {
    let bundled = prices::bundled();
    match fetched {
        Some(mut fetched) if fetched.captured >= bundled.captured => {
            // It has carried every list before it already; only names it never
            // heard of are worth having.
            for (name, listed) in &bundled.names {
                fetched.names.entry(name.clone()).or_insert_with(|| listed.clone());
            }
            fetched
        }
        fetched => {
            let mut current = (*bundled).clone();
            if let Some(older) = fetched {
                current.carry(&older);
            }
            current
        }
    }
}
