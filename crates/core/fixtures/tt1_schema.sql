-- TokenTrail 1's database schema, exactly as TT1 leaves it (dumped from a real
-- usage.db with `.schema --nosys`): the legacy layout storage v2 migrates from.
CREATE TABLE usage_event (
    id INTEGER PRIMARY KEY,
    source TEXT NOT NULL,
    source_event_id TEXT NOT NULL,
    ts INTEGER NOT NULL,
    session_id TEXT,
    project TEXT,
    provider TEXT,
    model TEXT,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens INTEGER,
    cache_read_tokens INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER,
    ttft_ms INTEGER,
    is_subagent INTEGER NOT NULL DEFAULT 0,
    cost_usd REAL, estimated INTEGER NOT NULL DEFAULT 0, purpose TEXT, outcome TEXT, workspace TEXT, subagent_id TEXT, provider_name TEXT, mode TEXT, cache_write_1h_tokens INTEGER,
    UNIQUE(source, source_event_id)
);
CREATE INDEX idx_usage_ts ON usage_event(ts);
CREATE INDEX idx_usage_source_ts ON usage_event(source, ts);
CREATE TABLE ingest_state (
    source TEXT NOT NULL,
    path TEXT NOT NULL,
    offset INTEGER NOT NULL DEFAULT 0,
    watermark INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(source, path)
);
CREATE TABLE hidden_model (
    name TEXT PRIMARY KEY
);
CREATE TABLE project_color (
    project TEXT PRIMARY KEY,
    color TEXT NOT NULL
);
CREATE TABLE project_alias (
    alias TEXT PRIMARY KEY,
    canonical TEXT NOT NULL
);
CREATE INDEX idx_usage_model ON usage_event(model, ts);
CREATE INDEX idx_usage_project ON usage_event(project, ts);
CREATE INDEX idx_usage_session ON usage_event(source, session_id, ts DESC);
CREATE TABLE wackchatter_library (
    path TEXT PRIMARY KEY, library_id TEXT NOT NULL
);
CREATE TABLE wackchatter_provenance (
    event_id TEXT PRIMARY KEY, rank INTEGER NOT NULL
);
CREATE TABLE wackchatter_membership (
    event_id TEXT NOT NULL, library_id TEXT NOT NULL, session_id TEXT NOT NULL DEFAULT '',
    character_id TEXT NOT NULL DEFAULT '', rank INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY(event_id, library_id, session_id, character_id)
);
CREATE TABLE project_stack (
    project TEXT NOT NULL,
    tag TEXT NOT NULL,
    ord INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(project, tag)
);
CREATE TABLE "model_alias" (
             alias TEXT NOT NULL,
             canonical TEXT NOT NULL,
             from_ts INTEGER NOT NULL DEFAULT 0,
             until_ts INTEGER NOT NULL DEFAULT 9223372036854775807,
             PRIMARY KEY(alias, from_ts)
         );
CREATE TABLE project_identity (
    kind TEXT NOT NULL,
    value TEXT NOT NULL,
    canonical TEXT NOT NULL,
    seen_ts INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(kind, value)
);
CREATE TABLE project_ignore (
    prefix TEXT PRIMARY KEY,
    builtin INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE project_auto_link (
    id INTEGER PRIMARY KEY,
    ts INTEGER NOT NULL,
    folder TEXT NOT NULL,
    from_canonical TEXT,
    to_canonical TEXT NOT NULL,
    reason TEXT NOT NULL,
    snapshot TEXT NOT NULL,
    undone INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE usage_rollup (
             bucket TEXT PRIMARY KEY,
             hour INTEGER NOT NULL,
             source TEXT NOT NULL,
             model TEXT,
             project TEXT,
             session_id TEXT,
             estimated INTEGER NOT NULL,
             is_subagent INTEGER NOT NULL,
             priced INTEGER NOT NULL,
             n INTEGER NOT NULL,
             input_tokens INTEGER NOT NULL,
             output_tokens INTEGER NOT NULL,
             cache_read_tokens INTEGER NOT NULL,
             cache_write_tokens INTEGER NOT NULL,
             reasoning_tokens INTEGER NOT NULL,
             cost_sum REAL NOT NULL,
             min_ts INTEGER NOT NULL,
             max_ts INTEGER NOT NULL
         );
CREATE INDEX idx_rollup_hour ON usage_rollup(hour);
CREATE INDEX idx_rollup_model ON usage_rollup(model, hour);
CREATE INDEX idx_rollup_project ON usage_rollup(project, hour);
CREATE TRIGGER usage_rollup_v2_insert AFTER INSERT ON usage_event
         BEGIN INSERT INTO usage_rollup (bucket, hour, source, model, project, session_id, estimated, is_subagent,
                                   priced, n, input_tokens, output_tokens, cache_read_tokens,
                                   cache_write_tokens, reasoning_tokens, cost_sum, min_ts, max_ts)
         SELECT quote(new.ts / 3600000) || ',' || quote(new.source) || ',' || quote(new.model) || ',' || quote(new.project) || ',' || quote(new.session_id) || ',' || quote(new.estimated) || ',' || quote(new.is_subagent) || ',' || quote(new.cost_usd IS NOT NULL), new.ts / 3600000, new.source, new.model, new.project, new.session_id,
                new.estimated, new.is_subagent, new.cost_usd IS NOT NULL, 1, new.input_tokens,
                new.output_tokens, new.cache_read_tokens, new.cache_write_tokens,
                COALESCE(new.reasoning_tokens, 0), COALESCE(new.cost_usd, 0.0), new.ts, new.ts
         WHERE new.ts >= 0
         ON CONFLICT(bucket) DO UPDATE SET
             n = n + 1,
             input_tokens = input_tokens + excluded.input_tokens,
             output_tokens = output_tokens + excluded.output_tokens,
             cache_read_tokens = cache_read_tokens + excluded.cache_read_tokens,
             cache_write_tokens = cache_write_tokens + excluded.cache_write_tokens,
             reasoning_tokens = reasoning_tokens + excluded.reasoning_tokens,
             cost_sum = cost_sum + excluded.cost_sum,
             min_ts = MIN(min_ts, excluded.min_ts),
             max_ts = MAX(max_ts, excluded.max_ts); END;
CREATE TRIGGER usage_rollup_v2_delete AFTER DELETE ON usage_event
         BEGIN UPDATE usage_rollup SET
             n = n - 1,
             input_tokens = input_tokens - old.input_tokens,
             output_tokens = output_tokens - old.output_tokens,
             cache_read_tokens = cache_read_tokens - old.cache_read_tokens,
             cache_write_tokens = cache_write_tokens - old.cache_write_tokens,
             reasoning_tokens = reasoning_tokens - COALESCE(old.reasoning_tokens, 0),
             cost_sum = cost_sum - COALESCE(old.cost_usd, 0.0)
         WHERE bucket = quote(old.ts / 3600000) || ',' || quote(old.source) || ',' || quote(old.model) || ',' || quote(old.project) || ',' || quote(old.session_id) || ',' || quote(old.estimated) || ',' || quote(old.is_subagent) || ',' || quote(old.cost_usd IS NOT NULL) AND old.ts >= 0;
         DELETE FROM usage_rollup WHERE bucket = quote(old.ts / 3600000) || ',' || quote(old.source) || ',' || quote(old.model) || ',' || quote(old.project) || ',' || quote(old.session_id) || ',' || quote(old.estimated) || ',' || quote(old.is_subagent) || ',' || quote(old.cost_usd IS NOT NULL) AND old.ts >= 0 AND n <= 0;
         UPDATE usage_rollup SET (min_ts, max_ts) = (
             SELECT COALESCE(MIN(e.ts), usage_rollup.min_ts), COALESCE(MAX(e.ts), usage_rollup.max_ts)
             FROM usage_event e
             WHERE e.source = old.source AND e.session_id IS old.session_id
               AND e.ts >= old.ts / 3600000 * 3600000 AND e.ts < (old.ts / 3600000 + 1) * 3600000
               AND e.model IS old.model AND e.project IS old.project AND e.estimated = old.estimated
               AND e.is_subagent = old.is_subagent
               AND (e.cost_usd IS NOT NULL) = (old.cost_usd IS NOT NULL))
         WHERE bucket = quote(old.ts / 3600000) || ',' || quote(old.source) || ',' || quote(old.model) || ',' || quote(old.project) || ',' || quote(old.session_id) || ',' || quote(old.estimated) || ',' || quote(old.is_subagent) || ',' || quote(old.cost_usd IS NOT NULL) AND old.ts >= 0 AND (min_ts = old.ts OR max_ts = old.ts); END;
CREATE TRIGGER usage_rollup_v2_recount AFTER UPDATE ON usage_event
         WHEN new.ts >= 0 AND (old.ts, old.source, old.model, old.project, old.session_id, old.estimated, old.is_subagent, old.cost_usd IS NOT NULL) IS (new.ts, new.source, new.model, new.project, new.session_id, new.estimated, new.is_subagent, new.cost_usd IS NOT NULL) AND (old.input_tokens, old.output_tokens, old.cache_read_tokens, old.cache_write_tokens, old.reasoning_tokens, old.cost_usd) IS NOT (new.input_tokens, new.output_tokens, new.cache_read_tokens, new.cache_write_tokens, new.reasoning_tokens, new.cost_usd)
         BEGIN
             UPDATE usage_rollup SET
                 input_tokens = input_tokens + new.input_tokens - old.input_tokens,
                 output_tokens = output_tokens + new.output_tokens - old.output_tokens,
                 cache_read_tokens = cache_read_tokens + new.cache_read_tokens - old.cache_read_tokens,
                 cache_write_tokens = cache_write_tokens + new.cache_write_tokens - old.cache_write_tokens,
                 reasoning_tokens = reasoning_tokens + COALESCE(new.reasoning_tokens, 0)
                                    - COALESCE(old.reasoning_tokens, 0),
                 cost_sum = cost_sum + COALESCE(new.cost_usd, 0.0) - COALESCE(old.cost_usd, 0.0)
             WHERE bucket = quote(new.ts / 3600000) || ',' || quote(new.source) || ',' || quote(new.model) || ',' || quote(new.project) || ',' || quote(new.session_id) || ',' || quote(new.estimated) || ',' || quote(new.is_subagent) || ',' || quote(new.cost_usd IS NOT NULL);
         END;
CREATE TRIGGER usage_rollup_v2_move AFTER UPDATE ON usage_event
         WHEN (old.ts, old.source, old.model, old.project, old.session_id, old.estimated, old.is_subagent, old.cost_usd IS NOT NULL) IS NOT (new.ts, new.source, new.model, new.project, new.session_id, new.estimated, new.is_subagent, new.cost_usd IS NOT NULL)
         BEGIN UPDATE usage_rollup SET
             n = n - 1,
             input_tokens = input_tokens - old.input_tokens,
             output_tokens = output_tokens - old.output_tokens,
             cache_read_tokens = cache_read_tokens - old.cache_read_tokens,
             cache_write_tokens = cache_write_tokens - old.cache_write_tokens,
             reasoning_tokens = reasoning_tokens - COALESCE(old.reasoning_tokens, 0),
             cost_sum = cost_sum - COALESCE(old.cost_usd, 0.0)
         WHERE bucket = quote(old.ts / 3600000) || ',' || quote(old.source) || ',' || quote(old.model) || ',' || quote(old.project) || ',' || quote(old.session_id) || ',' || quote(old.estimated) || ',' || quote(old.is_subagent) || ',' || quote(old.cost_usd IS NOT NULL) AND old.ts >= 0;
         DELETE FROM usage_rollup WHERE bucket = quote(old.ts / 3600000) || ',' || quote(old.source) || ',' || quote(old.model) || ',' || quote(old.project) || ',' || quote(old.session_id) || ',' || quote(old.estimated) || ',' || quote(old.is_subagent) || ',' || quote(old.cost_usd IS NOT NULL) AND old.ts >= 0 AND n <= 0;
         UPDATE usage_rollup SET (min_ts, max_ts) = (
             SELECT COALESCE(MIN(e.ts), usage_rollup.min_ts), COALESCE(MAX(e.ts), usage_rollup.max_ts)
             FROM usage_event e
             WHERE e.source = old.source AND e.session_id IS old.session_id
               AND e.ts >= old.ts / 3600000 * 3600000 AND e.ts < (old.ts / 3600000 + 1) * 3600000
               AND e.model IS old.model AND e.project IS old.project AND e.estimated = old.estimated
               AND e.is_subagent = old.is_subagent
               AND (e.cost_usd IS NOT NULL) = (old.cost_usd IS NOT NULL))
         WHERE bucket = quote(old.ts / 3600000) || ',' || quote(old.source) || ',' || quote(old.model) || ',' || quote(old.project) || ',' || quote(old.session_id) || ',' || quote(old.estimated) || ',' || quote(old.is_subagent) || ',' || quote(old.cost_usd IS NOT NULL) AND old.ts >= 0 AND (min_ts = old.ts OR max_ts = old.ts); INSERT INTO usage_rollup (bucket, hour, source, model, project, session_id, estimated, is_subagent,
                                   priced, n, input_tokens, output_tokens, cache_read_tokens,
                                   cache_write_tokens, reasoning_tokens, cost_sum, min_ts, max_ts)
         SELECT quote(new.ts / 3600000) || ',' || quote(new.source) || ',' || quote(new.model) || ',' || quote(new.project) || ',' || quote(new.session_id) || ',' || quote(new.estimated) || ',' || quote(new.is_subagent) || ',' || quote(new.cost_usd IS NOT NULL), new.ts / 3600000, new.source, new.model, new.project, new.session_id,
                new.estimated, new.is_subagent, new.cost_usd IS NOT NULL, 1, new.input_tokens,
                new.output_tokens, new.cache_read_tokens, new.cache_write_tokens,
                COALESCE(new.reasoning_tokens, 0), COALESCE(new.cost_usd, 0.0), new.ts, new.ts
         WHERE new.ts >= 0
         ON CONFLICT(bucket) DO UPDATE SET
             n = n + 1,
             input_tokens = input_tokens + excluded.input_tokens,
             output_tokens = output_tokens + excluded.output_tokens,
             cache_read_tokens = cache_read_tokens + excluded.cache_read_tokens,
             cache_write_tokens = cache_write_tokens + excluded.cache_write_tokens,
             reasoning_tokens = reasoning_tokens + excluded.reasoning_tokens,
             cost_sum = cost_sum + excluded.cost_sum,
             min_ts = MIN(min_ts, excluded.min_ts),
             max_ts = MAX(max_ts, excluded.max_ts); END;
