# TokenTrail 2

Native Rust desktop app for macOS and Windows. `crates/core` owns collection,
SQLite, pricing and page queries. `crates/app` owns the Rune UI and sync service.

## Working here

- **Commit freely.** Agents are encouraged to make focused local commits without
  asking the user for permission. Leave unrelated changes untouched.
- Keep this file short. Put implementation details beside the code, regression
  cases in tests and integration contracts in `docs/`.

## Protect usage history

- Open harness data and TT1’s `usage.db` read-only. Source logs expire, so TT2
  may hold the only copy. Never delete history because a source disappeared.
- Keep transcript bodies and embedded portrait metadata out of WackChatter Stats.
- Use a scratch database or a copy for testing. Set `TOKENTRAIL_DB` for app runs
  and live snapshots. Opening a database can migrate it.
- Make migrations transactional and idempotent. Verify every row and column on
  a copy before using the dev database. Bump `ROLLUP_VERSION` for rollup schema
  or trigger changes.
- Stream logs and write through `Store::ingest`. Identify each call by a stable
  `(source, source_event_id)`. Advance each origin’s cursor after its events in
  the same batch. Idle syncs must write nothing.
- When collector output changes, bump its `FORMAT` and use `reread_once` scoped
  to its cursors. Skip the bump for performance-only changes.
- Store timestamps in epoch milliseconds. Sum uncached input, output, cache reads
  and cache writes. Never add reasoning or one-hour writes twice. Keep estimates
  separate from measured usage and never price estimated tokens.
- Preserve raw models and paths. Use `MODEL_ALIAS_JOIN` for dated aliases,
  `project_id` for paths and `usage_rows` for rollups. Respect hidden models
  in analytics and keep exports complete.
- Use `pricing.json` only for overrides. Preserve dated rates and bump `RULES`
  when pricing logic changes costs.

## UI

- Keep SQLite off the UI thread. Send writes to `service.rs` via `Command`.
  Load snapshots through `rune::Latest`. Keep the previous view and interaction
  state during refresh. Ignore stale or identical results.
- Follow `design/void/`. Reuse `theme.rs`, `motion.rs` and shared widgets.
  Use `est.` for cost and default ranges to `all`. Keep stable element keys,
  respect Reduce Motion and avoid new idle redraws.

## Checks

Run the relevant tests and `cargo clippy --workspace` for Rust changes.

```sh
cargo test -p tokentrail-core
cargo test -p tokentrail
cargo run -p tokentrail -- --snap /tmp/overview.png --scene overview --settle --size 1240x820
```

Compare changed UI scenes with `design/void/`. For data changes, run the
relevant example with `cargo run --release -p tokentrail-core --example NAME -- ARGS`.

- Collectors — run `sync_audit <new.db> --compare <copy.db> [collector]` before
  and after. Check memory and explain any changed event fields.
- Storage or queries — run `page_timings <copy.db>` before and after.
- Pricing or WackCore — run `price_audit <copy.db>` and explain every cost change.
  It rewrites the copy. Keep WackCore on `main`.

## Rune

Pin `rune` and `rune-update` to the same revision and match Rune’s Rust toolchain.
On upgrades run `cargo update -p rune`, build, run both suites and recheck snapshots.
Install `rune-cli` from that revision for `rune bundle -p tokentrail --format app`.
Keep `install_if_asked()` first in `main` for Windows setup.
