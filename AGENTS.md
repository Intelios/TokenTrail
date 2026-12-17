# TokenTrail 2 — Workspace Instructions

TokenTrail is a desktop app that aggregates AI usage across local tools (ZCode, Claude Code, Codex, OpenCode, Gemini CLI, Antigravity, Devin CLI, DeepSeek Harness, Vibe, WackChatter, WackCode). **TokenTrail 2** (this branch, `tokentrail2`) is a ground-up native rebuild: pure Rust, with a GPU-rendered UI in [Rune](https://github.com/anomalyco/rune) in the **void** design. TokenTrail 1 (Tauri + SvelteKit) lives on `tokentrail-1-legacy`; `master` stays on TT1 until TT2 ships.

Vibe note: `vibe.rs` reads Mistral Vibe 3's `~/.vibe/logs/session/unified/<session-id>/journal/*.jsonl` and metadata read-only. Every reply occurs twice (`action_result` and `core_input`); only `core_input` → `completion_succeeded` is a call, with stable `(session_id, action_id)` identity and the input's deterministic epoch-ms clock. Input includes cache reads/writes, output includes reasoning: subtract caches from input and never add reasoning to output. Runtime snapshots supply historical cwd/model pins; `session_relocated` records change them inside a segment. Subagents have their own session and parent id. Re-read changed sessions as units to preserve cross-segment context. Vibe retains only two journal segments, so calls pruned before collection cannot be reconstructed honestly; legacy summary-only logs and cumulative projection totals are deliberately not counted as requests.

WackChatter note: its collector is the only one that reads two places for one source, and the only one that reads more than one origin. `~/.wackchatter/usage/v2/*/*.jsonl` is a retained ledger the app writes by default (explicit off choices survive); legacy `usage.jsonl` and its `.1` rotation are also read — the only record of generations that never become a stored message (Arena rounds, rolling summaries, memory extraction, persona derivation). `<library>/chats.db` holds the transcripts, which carry per-swipe counts going back years; `~/.wackchatter/library.json` is how it is found, because the library moves. The two overlap for ordinary replies and dedupe on the generation id WackChatter mints per request, so `wackchatter.rs` is also the worked example of why event identity has to be stable.

WackCode note: `wackcode.rs` reads only the usage ledger WackCode writes for TokenTrail (`docs/wackcode-usage-v1.md`), never its chats or sessions. Both generations write the same v1 contract: 2.x (Tauri and React) and 3.0 (the native Rust remake) share the record shape exactly. The bundle decides the folder: release builds of either write `~/Library/Application Support/com.wackcode.desktop/usage/v1/`, dev builds `com.wackcode.desktop.dev/usage/v1/`, and every 3.0 build so far is a dev build. `wackcode::roots` lists both, and each gets its own Settings row under the one source. Every writer names its own file and records are keyed `(wackcode, id)`, so a 2.x and a 3.0 install running side by side never collide. A record does not say which generation wrote it, so do not guess one from id formats; a split needs an additive field in the contract first.

Antigravity note: its collector reads `~/.gemini/antigravity/conversations/*.db` — per-conversation SQLite files whose `gen_metadata` rows are protobuf blobs (ChatModelMetadata wire layout, hand-parsed in `antigravity.rs`). The internal format is undocumented and may change between Antigravity releases; the wire reader is deliberately tolerant and skips unparseable rows.

Devin CLI note: its collector reads `~/.local/share/devin/cli/sessions.db` — one SQLite store whose `message_nodes` rows are JSON chat messages; assistant rows carry provider token counts in `metadata.metrics`, and the node forest stores every assistant message **twice** (two nodes, one `message_id`), so event identity is `(session_id, message_id)` and the twin must never count as a second generation. While the CLI runs, essentially all data lives in the WAL (the main file can be near-empty): a readonly connection reads it fine while the CLI holds the database open, but after a crash the WAL is unrecoverable without write access and the collector quietly reports nothing until the CLI next opens and checkpoints. `transcripts/*.json` beside the database are exports of the same conversations and are deliberately not read.

DeepSeek Harness note: its collector reads `~/.dsh/sessions/<encoded-cwd>/<session-id>/session.v4.jsonl.zstd`. Each file is a run of concatenated zstd frames over a JSONL event log, so it is decompressed whole (`ruzstd`, pure Rust) rather than tailed; a per-file mtime watermark skips unchanged files and events upsert on `(session id, message id)`. Only `assistant/message` rows carry `usage` (`inputTokens` already excludes `cacheReadTokens`; `totalTokens = input + output + cache_read`), and the provider is usually `ollama` even though the model prices against the bundled DeepSeek table. Subagents are separate session files (`origin: "subagent"`, `parentSession`), so their calls are counted from their own file and never repeat in the parent. The folder name is a lossy encoding of the cwd, so the project comes from the header's `cwd`. Its own workspaces live under `~/Documents/deepseek-harness/` (chats with no folder chosen land in `default-workspace` there), which counts as Unknown. The credentials file, `storages/session_projcache/*.json` and the Electron profile under `~/Library/Application Support/@deepseek-ai/` are deliberately not read.

## Repository layout

- `crates/core/` — `tokentrail-core` (`tt_core`): the data layer, lifted from TT1's `src-tauri/src` with no UI and no async runtime. Every function blocks; callers run them off the UI thread.
  - `collectors/` — one file per harness that reads harness-owned files/SQLite read-only and normalizes rows into `UsageEvent`s.
  - `store.rs` — TokenTrail's own SQLite: one writer plus at most two pooled readers, WAL, bounded page cache and WAL size.
  - `tt1_import.rs` — finding TT1's `usage.db`, the first-launch copy (SQLite online backup API) and the idempotent `merge_from_tt1`.
  - `pages/` — one query per screen returning a `PartialEq` snapshot (`pages/overview.rs` → `OverviewPage`).
  - `aggregate.rs` — TT1's query library (rollup readers, alias/hidden/project resolution, standings); pages build on it.
  - `project_id.rs` — path/identity inspection for projects: `file://`/`%XX` normalisation, git remote parsing, linked worktree vs submodule vs plain repo, `.git` inode identity and ignore-rule matching.
  - `pricing.rs` + `pricing/pricing.json` — bundled list prices; `families.rs` — model → maker family.
  - `wackchatter.rs` — WackChatter Stats (libraries, characters, portraits, handoff identity check).
  - `export.rs` — full-history CSV/JSON export.
  - `models.rs` — `UsageEvent`, `Source` enum, shared types. `fixtures/` — sample harness files for tests.
- `crates/app/` — `tokentrail`, the Rune binary.
  - `main.rs` — `AppSpec`, fonts, headless scenes; `service.rs` — the sync thread; `state.rs` — `State` and `poll`.
  - `theme.rs` — void tokens, type scale, glows, brand colours; `format.rs` — number/date formatting.
  - `shell.rs` — header, nav; `pages/` — one view per screen; `widgets/` — glow chart, bars, ring, week grid.
  - `fixture.rs` — deterministic data for headless snapshots, plus the `live` scene that reads the dev database.
  - `assets/fonts/` — Geist and Geist Mono (SIL OFL 1.1, `OFL.txt`); `assets/icons/` — app icons.
- `design/void/` — the approved void mockups (`*.dc.html`, served with `python3 -I -m http.server` from that folder). Pages are ported from these.
- `docs/` — the WackChatter, WackCode and Vibe integration contracts.

## Build / run / check

```bash
cargo test -p tokentrail-core          # the data layer (TT1's whole suite plus TT2's)
cargo test -p tokentrail               # headless UI tests (Rune Runtime)
cargo run -p tokentrail                # the app, on tokentrail2-dev.db
cargo run -p tokentrail -- --merge-tt1 # merge TT1's history again on this launch
cargo clippy --workspace
```

Headless snapshots (debug builds; these never start the sync service):

```bash
cargo run -p tokentrail -- --list-scenes
cargo run -p tokentrail -- --snap /tmp/overview.png --scene overview --settle --size 1240x820
cargo run -p tokentrail -- --snap /tmp/live.png --scene live --settle   # real data, read-only
```

`rust-toolchain.toml` pins the toolchain to Rune's (`1.99.1`); bump both together. Rune is pre-release and pinned to one `dev` rev in the workspace `Cargo.toml` (`rune` and `rune-kit` must share URL and rev). To bump: read `git show <rev>:Cargo.toml` upstream, update both lines, `cargo update -p rune`, build, run every test and re-check the headless snapshots.

## Data and files

- TT2's database is `<data dir>/TokenTrail/tokentrail2.db` (`tokentrail2-dev.db` in debug builds; `TOKENTRAIL_DB` overrides the path). TT1's `usage.db` sits beside it and is **never written**: opened read-only, it is both the import source and a standing backup.
- First launch with no TT2 database copies TT1's whole database (events, cursors, aliases, hidden models, project rows, WackChatter provenance) and runs TT2's migrations on the copy. `merge_from_tt1` afterwards only adds events TT2 lacks: it never overwrites a TT2 row and never copies TT1's read cursors.
- No loose backups: TT1 left a full-size `.bak` before its accounting migration; TT2's migrations rely on transactions instead.
- The WAL is checkpointed (`TRUNCATE`) after every sync pass that wrote, and `journal_size_limit` caps what a big transaction leaves behind.

## Architecture rules

- **The UI thread never touches SQLite.** `service.rs` owns every write on its own thread: open/import, TT1's startup repairs (`reprice_all`, `ensure_project_aliases`, merge), then `collectors::sync_all` every 30 s. Page snapshots are computed by `rune::Latest` on Rune's worker pool over a shared `Arc<Store>`.
- **A refresh never reloads the page.** `poll` asks for the snapshot keyed by `(range, generation)` with `request_if_changed`, and `state::land` swaps it in only when it differs (`PartialEq`). An identical snapshot keeps the same `Arc`, commits nothing and draws nothing. The previous snapshot stays on screen until the new one lands; there is no loading state after the first. Hover and tooltip state live apart from the data and survive refreshes. Latest-wins means an answer for an older range or generation can never land over a newer one. Keep all of this for every new page: add its snapshot to `pages/`, its query to `State`, and its landing to `poll`.
- **`Shared::generation` only moves when stored data changed.** It follows `Store::generation()`, which the upsert's `WHERE … IS NOT …` guard keeps still on identical re-reads. Collectors re-read overlapping windows on purpose, so keep that guard on any new write path.
- **Zero work at rest.** `poll` returns true only when something visible changed; the idle window draws nothing (0 % CPU between syncs). Don't add timers or animations that keep frames running.
- **Backend never writes to harness files/databases.** All collectors open external databases read-only (`store::open_readonly`) and read log files with `read_tail`. TokenTrail's own database is the only writable store.
- **Event identity is (source, source_event_id).** New collectors must provide stable IDs so re-ingestion is idempotent; the store upserts on conflict.
- **An estimated count is not a measured one.** `usage_event.estimated` marks tokens the reporting app worked out itself because the provider reported none. Only WackChatter ever sets it. Never merge the two in a figure that reads as measured, and never derive a cost from an estimated row.
- **Thread / subagent handling matters.** Claude Code flags `subagents/` paths and `isSidechain`; Codex uses `thread_source == "subagent"`. Keep subagent detection with the collector that knows the harness schema.
- **Model strings are normalized before pricing lookup** (`pricing::normalize_model`); families come from `families::family_for`. The UI never prices anything.

## UI: the void design

- OLED black ground, no hard lines anywhere: edges fade (`mask_linear`), bars are gradients, tooltips are frosted (`backdrop_blur`), glows are `drop_shadow` (`theme::glow`). Lowercase nav; the active word lights up with a glowing bar springing in under it (`shell::nav_word`, which keeps its padding constant so neighbours never move).
- Geist for UI and numerals, Geist Mono for figures, via `AppSpec::fonts`; the type scale lives in `theme.rs`.
- Brand-locked maker colours at full strength: `theme::source_color` for harnesses, `theme::family_stops` for model families (Gemini's sweep; ink brands like Grok inverted for black). Never invent per-model pastel shades.
- Every element that persists across refreshes has a stable `.key()`, so Rune retargets springs instead of remounting. Numbers roll with `rune_kit::RollingText`; Reduce Motion is handled by Rune.
- User preferences from design reviews: label cost "est." only, no note bands or explanatory footers, no pill chips/badges (small drawn glyphs instead), no period-over-period arrows, ranges default to "all", no input/output column, lists must scroll/sort/search at real scale, stats spread across the full width, screens about one window tall.
- Check UI changes with headless snapshots against `design/void/` before running the app.

## Coding conventions

- Rust: `?`/`.map_err(|e| format!("...: {e}"))` for errors that reach the UI as `String`.
- Rust formatting is in i64/i64 optionals; reasoning tokens are never included in "total tokens" — see `aggregate.rs` constant `TOKENS`.
- **Token buckets are normalized at the collector boundary (accounting v1).** `input_tokens` is non-cached input only (never includes cache read or write, however the harness shapes its usage); `output_tokens` always includes output-billable reasoning/thinking, with `reasoning_tokens` the informational subset inside it; `cache_write_tokens` is the whole cache write, with `cache_write_1h_tokens` the 1-hour-TTL subset inside it (nullable — NULL means the split was never recorded, and pricing then treats the write as 5-minute). Collectors that read inclusive-input harnesses (Codex, ZCode, Gemini) subtract at ingest; a one-time `accounting_version` migration in `store.rs` normalized pre-fix history the same way. Event identity is always built from raw provider values, never normalized counts, so re-ingestion after a normalization change upserts in place.

## Data / schema gotchas

- Timestamps are stored as **epoch milliseconds** in `usage_event.ts`.
- OpenCode stores seconds in some builds; `opencode.rs` multiplies values `< 100_000_000_000` by 1000.
- `aggregate.rs` computes "active days" and streaks in UTC; the current streak intentionally tolerates "today hasn't happened yet".
- Model display names resolve through the `model_alias` table (alias → canonical) at query time in `aggregate.rs`; raw `usage_event.model` is never rewritten. Merge/unmerge commands live in `store.rs` (`merge_models`, `remove_aliases_for`).
- **Alias rows are time segments.** A floating API name (`deepseek-flash` always means the newest Flash) can show as different models over time, so `model_alias` is keyed `(alias, from_ts)` over half-open `[from_ts, until_ts)` epoch-ms ranges (`until_ts = i64::MAX` when open-ended). Every join must be `store::MODEL_ALIAS_JOIN` (`a.alias = u.model AND u.ts >= a.from_ts AND u.ts < a.until_ts`) — a test in `aggregate.rs` rejects a bare join. Segments of one alias never overlap, which is what keeps the join from duplicating rows; only `write_segments` in `store.rs` lays them out. `split_model_alias` / `remove_model_alias_segment` manage cutovers; a plain rename or merge of a raw name fills only the time it still shows as itself. `wackchatter.rs` reads `chats.db`, which can't join the table, so it inlines the segments with `alias_case_sql`.
- **A project is a repository identity, not just a path.** `usage_event.project` stays the raw cwd; `project_alias` stays the only grouping table (`PROJECT` in `aggregate.rs` is still one flat join). Resolution lives in `fold_project_alias` (`store.rs`) and runs the ladder in this order: (1) a recorded alias row wins, by the raw string then the normalised key; (2) `project_identity` — the same git remote, or the same `.git` inode — names the project again however the folder moved; (3) `project_ignore` sends the folder to the `unknown` bucket; (4) the nearest repository root; (5) the folder itself. `project_id.rs` owns the filesystem half: `file://`/`%XX` normalisation, `.git` dir vs **linked worktree** (`commondir` → main checkout) vs **submodule** (no `commondir`, stays its own project), remote parsing, and the `dev:ino` identity (unix only).
- **Alias rows are keyed by the string the harness wrote.** The aggregate join is `pj.alias = u.project`, so a row must exist under the *raw* path; the normalised spelling is written alongside it when it differs. Never normalise only one side.
- **A project follows its live path, but only on evidence.** When identity matches a canonical whose folder no longer exists and the observed repository root does, `repoint_project` moves the canonical to the live root (history, colour, stack and `project_identity` rows follow, the old path keeps an alias so `/projects/<old>` still resolves). A missing path alone never re-links anything — an unplugged drive is not a moved project.
- **Stickiness is absolute.** A folder with a recorded row is never re-decided: that is what keeps "Keep separate" and manual merges intact, and it is why a dead canonical only repoints when a *new* folder carries the identity. `merge_projects` accepts folder aliases as names (each is resolved through `project_canonical` first). `unmerge_projects` pins the folder with a self-mapping and only lets a folder that *is* a repository's main checkout claim that repository's remote identity, so a pinned worktree does not capture the next worktree of the same repo.
- **Automatic links are logged and undoable.** `project_auto_link` stores the reason (`remote` / `inode` / `worktree`) and a JSON snapshot of the affected `project_alias` / `project_color` / `project_stack` rows; `undo_project_auto_links` restores that snapshot, pins the folder and marks the entries undone (newest first, pruned to 200). Guesswork never lands here — `aggregate::project_suggestions` offers three kinds and Settings applies them only on click: `same_name` (a moved folder), `inside` (a dead folder under a live project) and `subfolder` (a live folder inside a live project that never folded because that project is not a repository). A live project that contains several other live projects is treated as a container and never offered as an `inside` target.
- **Ignored paths count as Unknown, never disappear.** `project_ignore` is seeded once (watermark `project_ignore_seeded`) with `~`, temp dirs, `~/Library/Application Support/`, the ZCode and Codex sandboxes; a rule ending in `/` covers a subtree, one without covers exactly that path. Adding or removing a rule rewrites the recorded folders it covers; totals, `export::export_rows` and the `unknown` bucket are untouched. `aggregate.rs` excludes the canonical `unknown` from achievements and Wrapped's top project.
- **Floating names have dated prices.** A `pricing.json` family can carry `history: [{ "until": "YYYY-MM-DD", "rates": {…} }]`, and `cost_for` takes the event's `ts`. When a floating name's price changes, move the old `rates` into `history` with `until` set to the release date instead of overwriting them; the fingerprint change then reprices history correctly. Price dates are bundled provider facts and separate from the user's display-name cutovers.
- User-hidden models live in the `hidden_model` table (display names); every aggregate query in `aggregate.rs` excludes them via the `NOT_HIDDEN` fragment. Hiding never touches event data; `export::export_rows` is unfiltered. `NOT_HIDDEN` runs once per event, so it puts an uncorrelated `IN` list in front of its per-time correlated check; keep that shape.
- **Queries about one model, family or project narrow before they filter.** Each has an exact display-name test (`SHOWS_AS_1`/`SHOWS_AS_2`, `family_shows_as`, `PROJECT = ?n`) and a narrowing that may only skip rows that cannot match (`model_rows`, `family_rows`, `project_rows`: a raw-name or raw-folder `IN` list). Over the rollup the narrowing goes inside `usage_rows_where` and the exact test outside; over `usage_event` they sit side by side (`MODEL_IS_1`/`MODEL_IS_2`), so SQLite walks `idx_usage_model`/`idx_usage_project`. The model forms add `OR model IS NULL` because NULL models show as `unknown`. Family parameters are numbered (`holes`), never bare `?`: the narrowing repeats in every branch of `usage_rows_where`, and bare `?` binds by position in the text.
- **`daily_standings` is memoised on the `Store`** (`store.standings`), keyed by `standings_key`: the ingest generation, row count, newest id, alias segments and hidden names. Big-6, the leaderboard, the podium, both champion badges, family member lists and the overview's active days all read it instead of scanning every event. If it ever reads another table, add that table to the key. Fetch it before `store.read_conn()`: an in-memory store's only connection is the writer behind a mutex, and taking it twice on one thread deadlocks.
- **Aggregates read the hourly rollup, not every event.** `usage_rollup` (`store.rs`) is `usage_event` summed per UTC hour × source × raw model × raw project × session × `estimated` × `is_subagent` × priced (`cost_usd IS NOT NULL`), with a reasoning-token sum beside the four token columns — a few thousand rows where there are hundreds of thousands of events. Triggers on `usage_event` keep it exact through every write path, so ingest code never touches it; `ensure_rollup` lays it out again when no triggers of the current `ROLLUP_VERSION` exist or its event count disagrees, and `reprice_all` drops the triggers and rebuilds instead of firing one per row. It is derived, so it lives outside `SCHEMA`: change the table or a trigger and bump `ROLLUP_VERSION`. Queries read it as `FROM {usage_rows(Some("?1"))} u` (`None` for all time; `usage_rows_where` with a narrowing for one model, family or project) in place of `usage_event u … u.ts >= ?1`. A row stands for `u.n` events, so `COUNT(*)` is `SUM(u.n)`, `MIN(ts)`/`MAX(ts)` are `MIN(u.min_ts)`/`MAX(u.max_ts)`, and a per-event count (`THEN 1`) is `THEN u.n`. Its `ts` is its first event's: enough for UTC `date()`/`strftime('%H')`, the alias join and `NOT_HIDDEN`, and buckets that straddle a mid-hour alias cutover, the window's partial first hour and pre-1970 rows come from `usage_event` (`usage_rows_read_as_events`, `narrowed_rows_read_as_events` and `rollup_follows_every_write` pin it). Achievement milestones need the call that crossed a tier, so `milestone_achievements` sums by hour and reads only the crossing hour's events in order. Anything that needs another column — purpose, mode, outcome, timing, provider (the WackCode page, the comparison's speed figures, call timelines) — stays on `usage_event`; a new column a query needs goes into the rollup's key or sums, not around it. Days and hours are UTC on purpose; a local-time grouping would split hour buckets in half-hour time zones. The one exception is the overview's "when you work" grid (`pages/overview.rs`), which shifts each whole rollup hour to local wall-clock time with `jiff` (DST-correct per bucket; half-hour zones land on the hour).
- Cost is an **API-equivalent estimate** from bundled list prices, not actual subscription spend. In the UI, label it "est." and nothing longer: no disclaimers or note bands.
- `pricing.json` lists exact models and prefix-ordered families. If you add a new model family, add an entry with a longer-specific prefix *before* catch-all prefixes.
- **Read cursors are per source *and* per thing-being-read.** `wackchatter.rs` keys its watermark on the library's `.wackchatter` marker `created`, because a machine can hold more than one WackChatter library and the pointer names whichever booted last. A cursor shared across them hides the older library's history permanently — nothing in a skipped library is ever modified later than a cursor that has already passed it. Any future collector whose target can be swapped underneath it has the same trap.
- **A cursor must advance by the column its query filters on.** `wackchatter.rs` filters `chats.modified` and so advances on `chats.modified`, not on the event timestamp it just parsed. They are different clocks — `gen_finished` is when the provider stopped writing, `modified` is when the chat was next saved — and they only look interchangeable while they happen to be seconds apart.
- **A source can have more than one origin.** `store::remember_path` / `known_paths` register every WackChatter library seen, and `collect_db` reads all of them rather than only the one the pointer currently names, so a second install does not go stale the moment its sibling launches. A registered path is skipped when missing, never forgotten: an unplugged drive is not a deleted library.
- Schema changes need **both** an edit to the `SCHEMA` string in `store.rs` and an idempotent `ALTER TABLE` in `Store::open` — `CREATE TABLE IF NOT EXISTS` leaves an existing database untouched. `estimated` is the worked example.
- Costs are stored per event at ingest time (`store.rs`), so changing `pricing.json` alone never updates history. Startup compares `pricing::pricing_fingerprint()` against the `pricing_fingerprint` watermark and runs `store::reprice_all()` when the embedded table changed. Thinking tokens are billed at the output rate for Antigravity only; other collectors' reported output already includes thinking.

## Tests

- Rust tests live in `#[cfg(test)]` blocks beside the code. Focused runs: `cargo test -p tokentrail-core codex`, `… tt1_import`, `… pages`.
- UI behaviour is tested headlessly with `rune::Runtime` in `crates/app/src/main.rs` (pointer, frames, `state::land`).
- CI (`.github/workflows/ci.yml`) runs both suites and builds the app on macOS and Windows for pushes to `tokentrail2`.

## Files to read before changing sensitive areas

- New harness source → read an existing collector (`claude_code.rs` is the most complete JSONL example; `wackchatter.rs` if the source needs both a log and a database) and `models.rs`. Adding a source means touching `models.rs` (enum + all three arms), `collectors/mod.rs` (the `runs` vec **and** `source_status`), and `theme.rs` (`source_color` / `source_label`) in the app.
- New page → read `state.rs`, `pages/overview.rs` (core and app), `shell.rs` and the page's mockup in `design/void/`.
- New aggregate → read `aggregate.rs`; page snapshots go in `crates/core/src/pages/`.
- Pricing model support → read `crates/core/src/pricing.rs` and `crates/core/pricing/pricing.json`.

## WackChatter Stats ownership

TokenTrail owns the WackChatter Stats destination. `crates/core/src/wackchatter.rs` queries
libraries read-only and returns typed statistics, never transcript bodies. Library
inventories are all-time and unfiltered; usage analytics honor aliases/hidden models.
Character Stats separate direct chats from per-speaker group participation. Portraits
are decoded/re-encoded to strip embedded card metadata before they reach the UI.

`wackchatter_provenance` protects measured/ledger data from weaker transcript imports;
`wackchatter_membership` separates generation identity from library/chat membership.
Keep both sides of the contract in `docs/wackchatter-integration.md` in sync with
WackChatter. Local handoffs must validate library identity and cannot create chats.
TT1's calendar and navigation regression tests were TypeScript (`tests/` on the
`tokentrail-1-legacy` branch); port them to Rust with the WackChatter page.
