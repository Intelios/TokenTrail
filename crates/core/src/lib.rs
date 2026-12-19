//! TokenTrail's data layer, shared by every front end: collectors that read
//! harness files read-only, TokenTrail's own SQLite store, bundled list
//! prices, project identity, and the queries the UI draws from.
//!
//! Nothing here knows about a UI or an async runtime. Every function blocks;
//! callers run them off the UI thread.

pub mod aggregate;
pub mod collectors;
pub mod export;
pub mod families;
mod migrate;
pub mod models;
pub mod names;
pub mod pages;
pub mod prices;
pub mod pricing;
pub mod project_id;
pub(crate) mod rollup;
mod schema;
pub mod store;
pub mod tt1_import;
mod wackcode;
pub mod wackchatter;
pub mod weights;

/// Model logos, from WackCore: whose a model is by its name, and the SVG.
pub use wackcore_logos as logos;
