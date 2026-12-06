# TokenTrail — Workspace Instructions

TokenTrail is a Tauri desktop app that aggregates AI usage across local tools (ZCode, Claude Code, Codex, OpenCode, Gemini CLI, Antigravity, Devin CLI, DeepSeek Harness, Vibe, WackChatter) and shows it in a SvelteKit + ECharts dashboard.

Vibe note: `vibe.rs` reads Mistral Vibe 3's `~/.vibe/logs/session/unified/<session-id>/journal/*.jsonl` and metadata read-only. Every reply occurs twice (`action_result` and `core_input`); only `core_input` → `completion_succeeded` is a call, with stable `(session_id, action_id)` identity and the input's deterministic epoch-ms clock. Input includes cache reads/writes, output includes reasoning: subtract caches from input and never add reasoning to output. Runtime snapshots supply historical cwd/model pins; `session_relocated` records change them inside a segment. Subagents have their own session and parent id. Re-read changed sessions as units to preserve cross-segment context. Vibe retains only two journal segments, so calls pruned before collection cannot be reconstructed honestly; legacy summary-only logs and cumulative projection totals are deliberately not counted as requests.

WackChatter note: its collector is the only one that reads two places for one source, and the only one that reads more than one origin. `~/.wackchatter/usage/v2/*/*.jsonl` is a retained ledger the app writes by default (explicit off choices survive); legacy `usage.jsonl` and its `.1` rotation are also read — the only record of generations that never become a stored message (Arena rounds, rolling summaries, memory extraction, persona derivation). `<library>/chats.db` holds the transcripts, which carry per-swipe counts going back years; `~/.wackchatter/library.json` is how it is found, because the library moves. The two overlap for ordinary replies and dedupe on the generation id WackChatter mints per request, so `wackchatter.rs` is also the worked example of why event identity has to be stable.

WackCode note: `wackcode.rs` reads only the usage ledger WackCode writes for TokenTrail (`docs/wackcode-usage-v1.md`), never its chats or sessions. Both generations write the same v1 contract: 2.x (Tauri and React) and 3.0 (the native Rust remake) share the record shape exactly. The bundle decides the folder: release builds of either write `~/Library/Application Support/com.wackcode.desktop/usage/v1/`, dev builds `com.wackcode.desktop.dev/usage/v1/`, and every 3.0 build so far is a dev build. `wackcode::roots` lists both, and each gets its own Settings row under the one source. Every writer names its own file and records are keyed `(wackcode, id)`, so a 2.x and a 3.0 install running side by side never collide. A record does not say which generation wrote it, so do not guess one from id formats; a split needs an additive field in the contract first.

Antigravity note: its collector reads `~/.gemini/antigravity/conversations/*.db` — per-conversation SQLite files whose `gen_metadata` rows are protobuf blobs (ChatModelMetadata wire layout, hand-parsed in `antigravity.rs`). The internal format is undocumented and may change between Antigravity releases; the wire reader is deliberately tolerant and skips unparseable rows.

Devin CLI note: its collector reads `~/.local/share/devin/cli/sessions.db` — one SQLite store whose `message_nodes` rows are JSON chat messages; assistant rows carry provider token counts in `metadata.metrics`, and the node forest stores every assistant message **twice** (two nodes, one `message_id`), so event identity is `(session_id, message_id)` and the twin must never count as a second generation. While the CLI runs, essentially all data lives in the WAL (the main file can be near-empty): a readonly connection reads it fine while the CLI holds the database open, but after a crash the WAL is unrecoverable without write access and the collector quietly reports nothing until the CLI next opens and checkpoints. `transcripts/*.json` beside the database are exports of the same conversations and are deliberately not read.

DeepSeek Harness note: its collector reads `~/.dsh/sessions/<encoded-cwd>/<session-id>/session.v4.jsonl.zstd`. Each file is a run of concatenated zstd frames over a JSONL event log, so it is decompressed whole (`ruzstd`, pure Rust) rather than tailed; a per-file mtime watermark skips unchanged files and events upsert on `(session id, message id)`. Only `assistant/message` rows carry `usage` (`inputTokens` already excludes `cacheReadTokens`; `totalTokens = input + output + cache_read`), and the provider is usually `ollama` even though the model prices against the bundled DeepSeek table. Subagents are separate session files (`origin: "subagent"`, `parentSession`), so their calls are counted from their own file and never repeat in the parent. The folder name is a lossy encoding of the cwd, so the project comes from the header's `cwd`. Its own workspaces live under `~/Documents/deepseek-harness/` (chats with no folder chosen land in `default-workspace` there), which counts as Unknown. The credentials file, `storages/session_projcache/*.json` and the Electron profile under `~/Library/Application Support/@deepseek-ai/` are deliberately not read.

## Repository layout

- `src/` — SvelteKit frontend (TypeScript, Svelte 5 runes, `echarts`).
- `src-tauri/` — Rust backend.
  - `src-tauri/src/collectors/` — one file per harness that reads harness-owned files/SQLite read-only and normalizes rows into `UsageEvent`s.
  - `src-tauri/src/store.rs` — TokenTrail's own SQLite (`usage.db`) in `app_data_dir`.
  - `src-tauri/src/project_id.rs` — path/identity inspection for projects: `file://`/`%XX` normalisation, git remote parsing, linked worktree vs submodule vs plain repo, `.git` inode identity and ignore-rule matching.
  - `src-tauri/src/aggregate.rs` — queries that power the UI.
  - `src-tauri/src/commands.rs` — Tauri command handlers.
  - `src-tauri/src/pricing.rs` — bundled list-price lookup table from `pricing/pricing.json`.
  - `src-tauri/src/models.rs` — `UsageEvent`, `Source` enum, shared types.
  - `src-tauri/fixtures/` — sample JSONL files used by tests.
- `static/` — favicon and logos.

## Build / dev / check commands

Use `bun` for the frontend:

```bash
bun install
bun run dev        # Vite dev server on localhost:1420
bun run build      # static SPA into build/
bun run check      # svelte-check + svelte-kit sync
```

Use `cargo` for the Tauri backend:

```bash
cd src-tauri
cargo build
cargo test
cargo clippy
```

The Tauri CLI is driven via `bun run tauri -- <cmd>`:

```bash
bun run tauri dev    # build frontend + launch desktop app
bun run tauri build  # production build
```

## Architecture rules

- **Frontend is a static SPA.** `adapter-static` with `fallback: "index.html"`; `src/routes/+layout.ts` sets `ssr = false`. Do not introduce server-side rendering or server routes.
- **Frontend never reads harness files directly.** All data comes from Tauri commands exposed through `src/lib/api.ts`. Add new commands in `commands.rs` and immediately expose them in `api.ts`.
- **Backend never writes to harness files/databases.** All collectors open external databases read-only (`store::open_readonly`) and read log files with `read_tail`. TokenTrail's own database is the only writable store.
- **Event identity is (source, source_event_id).** New collectors must provide stable IDs so re-ingestion is idempotent; the store upserts on conflict.
- **An estimated count is not a measured one.** `usage_event.estimated` marks tokens the reporting app worked out itself because the provider reported none. Only WackChatter ever sets it. Never merge the two in a figure that reads as measured, and never derive a cost from an estimated row.
- **Model strings are normalized before pricing lookup.** Use the same logic in both Rust (`pricing::normalize_model`) and TypeScript (`format.ts` source names). Do not duplicate pricing math on the frontend.
- **Thread / subagent handling matters.** Claude Code flags `subagents/` paths and `isSidechain`; Codex uses `thread_source == "subagent"`. Keep subagent detection with the collector that knows the harness schema.

## Coding conventions

- TypeScript: strict, `type: "module"`, Svelte 5 runes (`$state`, `$derived`, `$effect`, `$props`).
- Rust: `?`/`.map_err(|e| format!("...: {e}"))` for command errors; `Result<..., String>` to Tauri.
- Rust formatting is in i64/i64 optionals; reasoning tokens are never included in "total tokens" — see `aggregate.rs` constant `TOKENS`.
- **Token buckets are normalized at the collector boundary (accounting v1).** `input_tokens` is non-cached input only (never includes cache read or write, however the harness shapes its usage); `output_tokens` always includes output-billable reasoning/thinking, with `reasoning_tokens` the informational subset inside it; `cache_write_tokens` is the whole cache write, with `cache_write_1h_tokens` the 1-hour-TTL subset inside it (nullable — NULL means the split was never recorded, and pricing then treats the write as 5-minute). Collectors that read inclusive-input harnesses (Codex, ZCode, Gemini) subtract at ingest; a one-time `accounting_version` migration in `store.rs` normalized pre-fix history the same way. Event identity is always built from raw provider values, never normalized counts, so re-ingestion after a normalization change upserts in place.
- Frontend styling uses the **Marathon · Bone** design system defined in `src/app.css`: bone ground (`--bone`), 2px near-black rules (`--ink`), zero border-radius, block accent fills (`--org`, `--cyn`, `--acd`, `--mag`, `--vio`, `--blu`). Typography: Anton for display numerals, Inter Tight for UI text, IBM Plex Mono for data (bundled via `@fontsource/*`, imported in `+layout.svelte`). Shared color palette / tokens are in CSS variables; do not introduce new CSS-in-JS libraries.
- ECharts options build on the shared fragments in `src/lib/chartTheme.ts` (tooltip, axis, animation, stacked-band and donut helpers). Count-up numerals use `src/lib/AnimatedNumber.svelte`, inline sparklines `src/lib/Spark.svelte`. Entrance motion is CSS-only (`.up`, `.gw` keyframes in `app.css`) and must respect `prefers-reduced-motion`.
- Imports use SvelteKit aliases: `$lib/...` for shared code. No custom path aliases beyond that.

## Communication between layers

- **Commands never run on the main thread.** A plain `#[tauri::command] fn` runs on the main thread, which paints the window, so a query there freezes scrolling and animation and serialises every other invoke behind it. Anything that touches the store, the sync lock or the filesystem is an `async fn` that runs its body through `blocking()` in `commands.rs` (Tauri's blocking pool). Only trivial reads like `get_sync_passes` stay synchronous.
- Rust emits `sync-done` after each background sync with a `SyncDone { changed, stats }` payload. `changed` comes from `Store::generation()`, which only moves when ingest really changed something: the `usage_event` upsert has a `WHERE … IS NOT …` guard so an identical re-read is a no-op and counts zero in `processed`. Collectors re-read overlapping windows on purpose, so keep that guard on any new write path.
- `+layout.svelte` listens via `@tauri-apps/api/event` and dispatches `window.dispatchEvent(new CustomEvent('tt-sync'))` only when `changed` is true. The first pass can finish before the listener exists, so after subscribing the layout asks `get_sync_passes` (incremented before the emit) and refreshes once if it missed one.
- Every route that needs live data listens for `tt-sync` and calls `load()` again. Load once on mount from either a `$effect` or `onMount`, never both.
- Commands run in parallel, so responses can arrive out of order. Every `load()` takes a ticket (`const seq = ++loadSeq`) and writes state only while `seq === loadSeq`; otherwise a slow request for the previous model, range or pre-merge state overwrites the current one.
- Do not add a global Svelte store unless you are adding cross-route state; the event-based refresh is the current pattern.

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
- **Ignored paths count as Unknown, never disappear.** `project_ignore` is seeded once (watermark `project_ignore_seeded`) with `~`, temp dirs, `~/Library/Application Support/`, the ZCode and Codex sandboxes; a rule ending in `/` covers a subtree, one without covers exactly that path. Adding or removing a rule rewrites the recorded folders it covers; totals, `export_data` and the `unknown` bucket are untouched. `aggregate.rs` excludes the canonical `unknown` from achievements and Wrapped's top project.
- **Floating names have dated prices.** A `pricing.json` family can carry `history: [{ "until": "YYYY-MM-DD", "rates": {…} }]`, and `cost_for` takes the event's `ts`. When a floating name's price changes, move the old `rates` into `history` with `until` set to the release date instead of overwriting them; the fingerprint change then reprices history correctly. Price dates are bundled provider facts and separate from the user's display-name cutovers.
- User-hidden models live in the `hidden_model` table (display names); every aggregate query in `aggregate.rs` excludes them via the `NOT_HIDDEN` fragment. Hiding never touches event data; `export_data` is unfiltered. `NOT_HIDDEN` runs once per event, so it puts an uncorrelated `IN` list in front of its per-time correlated check; keep that shape.
- **Queries about one model, family or project narrow before they filter.** Each has an exact display-name test (`SHOWS_AS_1`/`SHOWS_AS_2`, `family_shows_as`, `PROJECT = ?n`) and a narrowing that may only skip rows that cannot match (`model_rows`, `family_rows`, `project_rows`: a raw-name or raw-folder `IN` list). Over the rollup the narrowing goes inside `usage_rows_where` and the exact test outside; over `usage_event` they sit side by side (`MODEL_IS_1`/`MODEL_IS_2`), so SQLite walks `idx_usage_model`/`idx_usage_project`. The model forms add `OR model IS NULL` because NULL models show as `unknown`. Family parameters are numbered (`holes`), never bare `?`: the narrowing repeats in every branch of `usage_rows_where`, and bare `?` binds by position in the text.
- **`daily_standings` is memoised on the `Store`** (`store.standings`), keyed by `standings_key`: the ingest generation, row count, newest id, alias segments and hidden names. Big-6, the leaderboard, the podium, both champion badges, family member lists and the overview's active days all read it instead of scanning every event. If it ever reads another table, add that table to the key. Fetch it before `store.read_conn()`: an in-memory store's only connection is the writer behind a mutex, and taking it twice on one thread deadlocks.
- **Aggregates read the hourly rollup, not every event.** `usage_rollup` (`store.rs`) is `usage_event` summed per UTC hour × source × raw model × raw project × session × `estimated` × `is_subagent` × priced (`cost_usd IS NOT NULL`), with a reasoning-token sum beside the four token columns — a few thousand rows where there are hundreds of thousands of events. Triggers on `usage_event` keep it exact through every write path, so ingest code never touches it; `ensure_rollup` lays it out again when no triggers of the current `ROLLUP_VERSION` exist or its event count disagrees, and `reprice_all` drops the triggers and rebuilds instead of firing one per row. It is derived, so it lives outside `SCHEMA`: change the table or a trigger and bump `ROLLUP_VERSION`. Queries read it as `FROM {usage_rows(Some("?1"))} u` (`None` for all time; `usage_rows_where` with a narrowing for one model, family or project) in place of `usage_event u … u.ts >= ?1`. A row stands for `u.n` events, so `COUNT(*)` is `SUM(u.n)`, `MIN(ts)`/`MAX(ts)` are `MIN(u.min_ts)`/`MAX(u.max_ts)`, and a per-event count (`THEN 1`) is `THEN u.n`. Its `ts` is its first event's: enough for UTC `date()`/`strftime('%H')`, the alias join and `NOT_HIDDEN`, and buckets that straddle a mid-hour alias cutover, the window's partial first hour and pre-1970 rows come from `usage_event` (`usage_rows_read_as_events`, `narrowed_rows_read_as_events` and `rollup_follows_every_write` pin it). Achievement milestones need the call that crossed a tier, so `milestone_achievements` sums by hour and reads only the crossing hour's events in order. Anything that needs another column — purpose, mode, outcome, timing, provider (the WackCode page, the comparison's speed figures, call timelines) — stays on `usage_event`; a new column a query needs goes into the rollup's key or sums, not around it. Days and hours are UTC on purpose; a local-time grouping would split hour buckets in half-hour time zones.
- Cost is an **API-equivalent estimate** from bundled list prices, not actual subscription spend. Mention this whenever UI text touches cost.
- `pricing.json` lists exact models and prefix-ordered families. If you add a new model family, add an entry with a longer-specific prefix *before* catch-all prefixes.
- **Read cursors are per source *and* per thing-being-read.** `wackchatter.rs` keys its watermark on the library's `.wackchatter` marker `created`, because a machine can hold more than one WackChatter library and the pointer names whichever booted last. A cursor shared across them hides the older library's history permanently — nothing in a skipped library is ever modified later than a cursor that has already passed it. Any future collector whose target can be swapped underneath it has the same trap.
- **A cursor must advance by the column its query filters on.** `wackchatter.rs` filters `chats.modified` and so advances on `chats.modified`, not on the event timestamp it just parsed. They are different clocks — `gen_finished` is when the provider stopped writing, `modified` is when the chat was next saved — and they only look interchangeable while they happen to be seconds apart.
- **A source can have more than one origin.** `store::remember_path` / `known_paths` register every WackChatter library seen, and `collect_db` reads all of them rather than only the one the pointer currently names, so a second install does not go stale the moment its sibling launches. A registered path is skipped when missing, never forgotten: an unplugged drive is not a deleted library.
- Schema changes need **both** an edit to the `SCHEMA` string in `store.rs` and an idempotent `ALTER TABLE` in `Store::open` — `CREATE TABLE IF NOT EXISTS` leaves an existing database untouched. `estimated` is the worked example.
- Costs are stored per event at ingest time (`store.rs`), so changing `pricing.json` alone never updates history. Startup compares `pricing::pricing_fingerprint()` against the `pricing_fingerprint` watermark and runs `store::reprice_all()` when the embedded table changed. Thinking tokens are billed at the output rate for Antigravity only; other collectors' reported output already includes thinking.

## Tauri configuration

- `src-tauri/tauri.conf.json`: devUrl `http://localhost:1420`, frontendDist `../build`.
- Default capability is `core:default` + `opener:default`; any new plugin permission must be added there.
- The app window default size is 1240×820 with a 940×640 minimum.

## Tests

- Rust tests live in `#[cfg(test)]` blocks inside each collector/aggregate/pricing file.
- Run focused tests per module: `cargo test codex`, `cargo test zcode`, etc.
- Frontend has no test runner configured yet; verify with `bun run check` and manual `bun run dev` + `bun run tauri dev`.

## Files to read before changing sensitive areas

- New harness source → read an existing collector (`claude_code.rs` is the most complete JSONL example; `wackchatter.rs` if the source needs both a log and a database) and `models.rs`. Adding a source means touching `models.rs` (enum + all three arms), `collectors/mod.rs` (the `runs` vec **and** `source_status`), `src/lib/format.ts` (`SOURCE_COLORS` / `SOURCE_LABEL`), `src/routes/+page.svelte` (`SOURCE_ORDER`) and the `?mock` fixture in `src/app.html`.
- New aggregate metric → read `aggregate.rs` and mirror types in both `commands.rs` and `src/lib/api.ts`.
- New UI route/page → read `src/routes/+layout.svelte` and `src/app.css` first.
- Pricing model support → read `src-tauri/src/pricing.rs` and `src-tauri/pricing/pricing.json`.

## WackChatter Stats ownership

TokenTrail owns the WackChatter Stats destination. `src-tauri/src/wackchatter.rs` queries
libraries read-only and returns typed statistics, never transcript bodies. Library
inventories are all-time and unfiltered; usage analytics honor aliases/hidden models.
Character Stats separate direct chats from per-speaker group participation. Portraits
are decoded/re-encoded to strip embedded card metadata before IPC.

`wackchatter_provenance` protects measured/ledger data from weaker transcript imports;
`wackchatter_membership` separates generation identity from library/chat membership.
Keep both sides of the contract in `docs/wackchatter-integration.md` in sync with
WackChatter. Local handoffs must validate library identity and cannot create chats.
Calendar and protocol regression tests run with `bun test tests`.
