//! WackCode's derived call categories, shared by its queries.
//!
//! The ledger stores `purpose` and `mode` separately. A main-thread call in Code
//! mode is the coding agent, and surfaces as `code`; only a Chat-mode turn keeps
//! `chat`. A missing mode is Code mode, as every record written before Chat mode
//! shipped was.

/// The derived purpose key. Column references are qualified for the `u` alias
/// used by WackCode queries.
#[allow(dead_code)]
pub(crate) const PURPOSE_KEY: &str = "CASE WHEN COALESCE(u.purpose,'chat')='chat' AND COALESCE(u.mode,'code')='code' \
    THEN 'code' ELSE COALESCE(u.purpose,'chat') END";

/// Housekeeping purposes support a chat rather than do its work; a chat's
/// headline models are built from every other purpose.
pub(crate) const HOUSEKEEPING: [&str; 6] = [
    "compaction",
    "title",
    "branch_summary",
    "goal_verification",
    "commit_message",
    "step_summary",
];

#[allow(dead_code)]
pub(crate) const WORK_PURPOSE: &str = "COALESCE(u.purpose,'chat') NOT IN ('title','compaction','branch_summary','goal_verification','commit_message','step_summary')";

/// The derived purpose key over WackCode's direct `event` joins: `jp` is the
/// purpose label and `dm` its mode label.
pub(crate) const PURPOSE_KEY_DIRECT: &str = "CASE WHEN COALESCE(jp.text,'chat')='chat' AND COALESCE(dm.text,'code')='code' \
    THEN 'code' ELSE COALESCE(jp.text,'chat') END";

