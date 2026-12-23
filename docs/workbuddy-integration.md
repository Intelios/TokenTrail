# WorkBuddy AI (Tencent)

TokenTrail reads the session transcripts that WorkBuddy AI, Tencent's coding
harness, keeps at `~/.workbuddy-ai/projects`. Verified against the desktop app
5.12.5. No WorkBuddy command, account API, credentials, or configuration changes
are needed.

## Records and identity

- `<projects>/<folder>/<session>.jsonl` is one session's transcript. The folder
  name is the session's working folder with its path separators replaced by
  `-`; each line carries `cwd` itself, so the folder name is never decoded.
- A model call is one assistant `message` line, or for a step that calls
  tools one `function_call` line. Its `providerData` holds `messageId` (the
  model response's id), `model` (the name used on the call), `requestModelId`
  (the model picked in WorkBuddy), a normalised `usage` block and the
  gateway's `rawUsage` payload. A step with parallel tool calls writes one
  `function_call` line per tool; they share the call's `messageId`, and only
  one of them carries the usage block. Project chats are mostly tool-calling
  steps and write no assistant `message` line for them.
- Event identity is `(source=workbuddy, messageId)`, independent of file
  names, line order and timestamps. A line with no `messageId` falls back to
  its session id and its own line id.
- The model stored is the name on the call (`kimi-k3.2-flash`,
  `deepseek-v4.1-flash`, `hy4-flash-free`), falling back to the picked id.
  WorkBuddy's own spellings are kept as written.
- Subagent transcripts are written under
  `<folder>/<parent session>/subagents/<agent id>.jsonl` and are read by the
  same walk, flagged as subagent calls.
- Timestamps are the line's `timestamp`, in epoch milliseconds.

## Tokens

WorkBuddy's gateway reports every model in one shape, and three makers' models
were checked against it (Kimi, DeepSeek, Tencent Hy4). The input total
includes cached tokens and cache writes, and the output includes reasoning.
TokenTrail keeps them apart:

- `inputTokens` less cache reads and cache writes is the uncached input,
  never below zero.
- The cached count in `inputTokensDetails` is the cache read.
- A cache write is the first positive of `cache_creation_input_tokens` and
  `prompt_cache_write_tokens` in `rawUsage`. No call has carried one yet, and
  WorkBuddy reports no split by lifetime.
- `outputTokens` is the output as reported; `reasoning_tokens` is kept beside
  it and never added on top.

Only assistant `message` lines with a usage block and `function_call` lines
with the call's usage are counted. User messages, reasoning items, the context
gauge (`context-usage`), terminal-state markers, titles, file snapshots, tool
results (`function_call_result`) and the `model-usage` and `credit-usage` lines
a late billing update writes are skipped. A call whose counts are all zero is
skipped. No count is estimated.

## Reading

Each transcript is read from a stored byte offset, one line at a time, and
only lines containing `"inputTokens"` are parsed. Message text is never parsed
or stored. A half-written last line waits for the next sync. A file that
shrank or was replaced is read again from its start, and the upsert leaves
what was already stored. A sync with nothing new writes nothing.

## Coverage limits

- WorkBuddy switches off its harness's 30-day transcript cleanup, so no
  scheduled cleanup deletes transcripts. TokenTrail keeps what it has read
  if a transcript disappears later.
- A call that produced no assistant message (failed or interrupted mid-stream)
  may leave its usage only on a `model-usage` line. No such line has been
  observed and this version does not count it.
- Sessions that ran in WorkBuddy's cloud, not on this machine, leave no local
  transcript.
- The app home is found from the home directory: `~/.workbuddy-ai`, or
  `%USERPROFILE%\.workbuddy-ai` on Windows. A home moved with
  `WORKBUDDY_CONFIG_DIR` is not followed.
- Subagent sessions and models from makers other than the three above were not
  run on a device with TokenTrail. The harness writes the same usage block for
  every model.
- Call duration and time to first token are in WorkBuddy's rotating runtime
  logs, which are not read.

## Pricing

Costs are API-equivalent estimates at list prices, as for every source, not
WorkBuddy credits and not what a WorkBuddy plan charges. Models WorkBuddy
lends from other makers carry that maker's list price, and the free periods
WorkBuddy runs are not carried.

- `kimi-k3.2-flash` is priced at $0.30 input, $0.006 cached input, $1.20
  output and $0.30 cache write per million tokens, per
  [Moonshot's pricing page](https://www.kimi.ai/resources/kimi-k3-2-flash-pricing).
- Hy4 flash (`hy4-flash`, and `hy4-flash-free` as the same model) is priced at
  $0.070 input, $0.003 cached input and $0.281 output per million tokens, per
  [Tencent's announcement](https://tencent.ai/blog/hy4-flash).
- Every other model of WorkBuddy's catalogue that has a list price comes from
  the models.dev list.
- WorkBuddy's `Fast` and `Max` picks (`auto`, `max-model`) name no model and
  are left unpriced.

Hunyuan models (`hy4…`, `hunyuan…`) group under the Hunyuan family.

## Validation

`cargo test -p tokentrail-core workbuddy` covers the token rules, assistant
messages and tool-calling `function_call` steps, the lines that are skipped, a
half-written line, a replaced file, the format re-read that picks up tool-call
usage already on disk, subagent transcripts, a machine without WorkBuddy, and
the source's registration, on a fixture built from real transcripts with their
text replaced.

An opt-in smoke test reads the local WorkBuddy files into a temporary
database, checks a second read finds nothing, and, while WorkBuddy still keeps
its runtime logs, that every call matches the one WorkBuddy logged for it:

```sh
WORKBUDDY_TEST_HOME="$HOME" cargo test -p tokentrail-core --lib local_workbuddy_history -- --ignored --nocapture
```

It imports no message text and never writes to WorkBuddy's files.
