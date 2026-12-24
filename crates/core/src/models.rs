use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Zcode,
    ClaudeCode,
    Codex,
    Opencode,
    Gemini,
    Antigravity,
    Devin,
    DeepseekHarness,
    Vibe,
    WackChatter,
    WackCode,
    Workbuddy,
    GrokBuild,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Zcode => "zcode",
            Source::ClaudeCode => "claude_code",
            Source::Codex => "codex",
            Source::Opencode => "opencode",
            Source::Gemini => "gemini",
            Source::Antigravity => "antigravity",
            Source::Devin => "devin",
            Source::DeepseekHarness => "deepseek_harness",
            Source::Vibe => "vibe",
            Source::WackChatter => "wackchatter",
            Source::WackCode => "wackcode",
            Source::Workbuddy => "workbuddy",
            Source::GrokBuild => "grok_build",
        }
    }

    pub fn display(self) -> &'static str {
        match self {
            Source::Zcode => "ZCode",
            Source::ClaudeCode => "Claude Code",
            Source::Codex => "Codex",
            Source::Opencode => "OpenCode",
            Source::Gemini => "Gemini CLI",
            Source::Antigravity => "Antigravity",
            Source::Devin => "Devin CLI",
            Source::DeepseekHarness => "DeepSeek Harness",
            Source::Vibe => "Vibe",
            Source::WackChatter => "WackChatter",
            Source::WackCode => "WackCode",
            Source::Workbuddy => "WorkBuddy",
            Source::GrokBuild => "Grok Build",
        }
    }

    /// Parse a stored `source` column value back into a `Source`.
    #[cfg(test)]
    pub fn from_str(s: &str) -> Option<Source> {
        match s {
            "zcode" => Some(Source::Zcode),
            "claude_code" => Some(Source::ClaudeCode),
            "codex" => Some(Source::Codex),
            "opencode" => Some(Source::Opencode),
            "gemini" => Some(Source::Gemini),
            "antigravity" => Some(Source::Antigravity),
            "devin" => Some(Source::Devin),
            "deepseek_harness" => Some(Source::DeepseekHarness),
            "vibe" => Some(Source::Vibe),
            "wackchatter" => Some(Source::WackChatter),
            "wackcode" => Some(Source::WackCode),
            "workbuddy" => Some(Source::Workbuddy),
            "grok_build" => Some(Source::GrokBuild),
            _ => None,
        }
    }
}

/// One model request, normalized across harnesses.
#[derive(Debug, Clone)]
pub struct UsageEvent {
    pub source: Source,
    pub source_event_id: String,
    /// epoch milliseconds
    pub ts: i64,
    pub session_id: Option<String>,
    pub project: Option<String>,
    pub provider: Option<String>,
    /// The provider's display name at record time (WackCode-only: custom
    /// connections have uuid ids, so the ledger also writes what the user
    /// typed). NULL for every other source and for old WackCode rows.
    pub provider_name: Option<String>,
    pub model: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_tokens: Option<i64>,
    pub cache_read_tokens: i64,
    /// All cache creation, whatever its TTL.
    pub cache_write_tokens: i64,
    /// The 1-hour-TTL subset inside `cache_write_tokens` (informational for
    /// totals, the way reasoning_tokens sits inside output_tokens): providers
    /// bill it higher than the 5-minute write, so pricing surcharges it. Only
    /// Claude Code reports the split; NULL means unknown (legacy rows) or not
    /// applicable (every other source), and pricing then treats the whole
    /// write as 5-minute.
    pub cache_write_1h_tokens: Option<i64>,
    pub duration_ms: Option<i64>,
    pub ttft_ms: Option<i64>,
    pub is_subagent: bool,
    /// The token counts are the app's own guess, not the provider's report.
    ///
    /// Harnesses all report real usage, so this is false for every one of them. It exists
    /// for sources that only sometimes get a number back — a count that was estimated and
    /// a count that was billed are different claims, and merging them would quietly turn
    /// one into the other.
    pub estimated: bool,
    pub purpose: Option<String>,
    pub outcome: Option<String>,
    pub workspace: Option<String>,
    pub subagent_id: Option<String>,
    /// The WackCode app mode that produced the call: `code` (the coding agent)
    /// or `chat` (Chat mode). WackCode-only: NULL for every other source and
    /// for WackCode rows written before Chat mode shipped, which read as code.
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IngestStats {
    pub source: String,
    /// Events inserted or changed; re-reading an identical event counts zero.
    pub processed: usize,
    pub error: Option<String>,
}

/// Payload of the `sync-done` event after each background pass. `changed` is
/// false when the pass stored nothing new, and the frontend then skips the
/// page refresh: the queries would only redraw identical numbers.
#[derive(Debug, Clone, Serialize)]
pub struct SyncDone {
    pub changed: bool,
    pub stats: Vec<IngestStats>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceStatus {
    pub source: String,
    pub display: String,
    pub path: String,
    pub found: bool,
}

/// A user-declared alias: events recorded as `alias` between `from_ts`
/// (inclusive) and `until_ts` (exclusive, `i64::MAX` when open-ended), in epoch
/// ms, are displayed as `canonical`. One raw name can have several segments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelAlias {
    pub alias: String,
    pub canonical: String,
    pub from_ts: i64,
    pub until_ts: i64,
}

/// A user-chosen chart color for a project, keyed by the project path exactly as
/// `usage_event.project` stores it. `color` is always lowercase `#rrggbb`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectColor {
    pub project: String,
    pub color: String,
}

/// A folder → project mapping: events recorded under `alias` count as `canonical`.
/// Filled automatically from the nearest enclosing git root, and adjustable by hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectAlias {
    pub alias: String,
    pub canonical: String,
}

/// User-assigned tech stack tags for a project, in display order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectStack {
    pub project: String,
    pub stack: Vec<String>,
}

/// One folder recorded in `usage_event.project`, with the project it counts under
/// and whether it still exists on disk. Non-path names (`WackChatter · Lyra`) are
/// never reported as missing.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectPathRow {
    pub path: String,
    pub canonical: String,
    pub exists: bool,
    pub events: i64,
    pub last_ts: Option<i64>,
}

/// An automatic link TokenTrail applied on its own: `folder` joined
/// `to_canonical`, either as a new alias or by moving the project away from
/// `from_canonical` because that path no longer exists. Undo restores the
/// snapshot taken before the change and pins the folder as its own project.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectAutoLink {
    pub id: i64,
    pub ts: i64,
    pub folder: String,
    pub from_canonical: Option<String>,
    pub to_canonical: String,
    /// `remote`, `inode` or `worktree`.
    pub reason: String,
    pub undone: bool,
}

/// A folder subtree hidden from Projects. Events under it still count in every
/// total; they land in the shared 'unknown' bucket instead of a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectIgnore {
    pub prefix: String,
    pub builtin: bool,
}

