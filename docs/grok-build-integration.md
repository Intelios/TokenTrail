# Grok Build (formerly Cursor)

TokenTrail reads the agent-host daemon log that Grok Build, the IDE formerly
named Cursor, writes at `~/.grok/agent-host-daemon/daemon.log`, and legacy
Cursor installs' same daemon log at `~/.cursor-agents/daemon.log`. Verified
against the Grok Build desktop app of 2026-12-24 (harness generation
1854f425ac6c). No Grok command, account API, credentials, or configuration
changes are needed. Both roots report as the one source, `grok_build`.

## Records and identity

- `daemon.log` is the only place a model call's measured tokens are retained:
  one DEBUG line `Setting token details for client token ring` per call,
  carrying `modelName`, `inputTokens`, `outputTokens`, `cacheReadTokens` and
  `cacheWriteTokens` in its trailing `meta={...}` object. The object is
  JavaScript console notation, not JSON, and is scanned key by key. The
  context-window gauges `usedTokens` and `maxTokens` on the same line are not
  usage and are never imported.
- The harness emits the line once per `executeToolStream` step, so a
  tool-calling turn produces one event per step, never a merged turn total.
  The `(model-stream-only)` spelling of the same line carries the same fields
  and is counted the same way.
- The usage line names no session. Correlation is positional: the
  `@anysphere/agent-host:turn-routing` line `Selected Agent Host turn runtime`
  maps a turn's `generationUUID` to its `conversationId` (the storage line
  `Turn terminal blob reads` repeats the pair as `turnId`/`sessionId`), and
  the harness logs `RunInference invocation=<generation uuid>-<step>-<suffix>`
  as each call completes, immediately before that call's token line. The
  daemon is single-threaded, so a token line is attributed to the most recent
  invocation; a token line whose invocation or routing is missing is imported
  with the session unknown, never guessed. A failed call writes no invocation
  and no token line, so it cannot poison the next call's attribution.
- The session's project is the first entry of `workspacePaths` in
  `sessions/<id>/meta.json`. Nothing else of the session is read: no
  transcripts, no `session.sqlite` content blobs, no IDE state, no auth or
  account data, no model catalog.
- Event identity is `(source=grok_build, origin, timestamp, model, raw
  input/output/cache counts)`, where origin is `grok` or `cursor` for the two
  roots. It is stable across re-reads and does not change if session
  correlation improves, because it never uses session or invocation ids.
- The model stored is `modelName` as written: `grok-4.7`, `grok-4.6`,
  `composer-2.5` and so on.
- Timestamps are the line's RFC 3339 prefix, in epoch milliseconds.

## Tokens

The harness's own cache-read-share calculation divides cache reads by
`inputTokens`, so the input total includes both cache buckets. TokenTrail
keeps them apart:

- `inputTokens` less cache reads and cache writes is the uncached input,
  never below zero.
- `outputTokens` is the output as reported. The log carries no reasoning
  count, so none is ever recorded or estimated.
- No count is estimated: the harness reports the provider's usage.

A call whose counts are all zero is skipped, as are lines with negative
counts, missing counts or an invalid timestamp.

## Reading

The log is read from a stored byte offset, one line at a time, and only lines
containing the routing, invocation or token-details markers are parsed. A
half-written last line waits for the next sync. When a tail starts after the
invocation whose usage it holds, the lines just before the cursor are scanned
once (bounded at 4 MiB) to rebuild the correlation context. Rotation,
truncation and replacement are detected by file identity plus a hash of the
bytes before the cursor, and the re-read upserts: what was already stored
stays exactly as it was. A sync with nothing new writes nothing.

## Coverage limits

- The daemon log is not a durable ledger: calls rotated or replaced away
  before TokenTrail's sync runs cannot be recovered. TokenTrail keeps
  everything it has already imported if the log or the whole `~/.grok`
  folder disappears.
- Concurrent conversations: Grok Build's daemon is single-threaded, but if a
  future build interleaves two conversations inside one step, a token line
  could attribute to the wrong session. The counts themselves are unaffected;
  totals and models are always correct.
- Reasoning tokens, call duration and time to first token are not in this
  record. The desktop's `molten.log` holds request timing but is not read.
- Side calls that never emit a token-details line are not counted.
- Legacy Cursor support shares the parser, but no real legacy log was
  available to validate against: it is covered by fixtures only.
- The older IDE's `state.vscdb` composer rows are not read: no real non-empty
  rows exist to validate them.
- The app home is found from the home directory. Channel-specific sibling
  folders (`agent-host-daemon-nightly` and the like) are not followed.

## Pricing

Costs are API-equivalent estimates at list prices, as for every source, not
what a Grok Build plan charges. `grok-4.x` models price from the models.dev
list. `composer-*` models have no verified list price and stay unpriced.

## Validation

`cargo test -p tokentrail-core grok_build` covers the token rules, multi-step
turns as one event per call, session and workspace attribution, a usage line
split from its routing across two syncs, failed turns, unattributed usage, a
half-written line, rotation and truncation, both roots in the one source, and
a machine without either app, on a fixture built from real logs with their
text replaced.

An opt-in smoke test reads the local Grok Build files into a temporary
database and checks a second read finds nothing:

```sh
GROK_BUILD_TEST_HOME="$HOME" cargo test -p tokentrail-core --lib local_grok_build_history -- --ignored --nocapture
```

It imports no message text and never writes to Grok Build's files.
