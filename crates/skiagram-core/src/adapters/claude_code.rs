//! Claude Code adapter — the MVP's fully implemented one.
//!
//! Reads `~/.claude/projects/<url-encoded-cwd>/*.jsonl` (READ-ONLY). Sub-agent
//! transcripts live in `<project>/<parent-session-uuid>/subagents/agent-<id>.jsonl`
//! and are attributed back to the parent via [`Session::parent_session`].
//!
//! Schema notes, VERIFIED against real local files (Claude Code v2.1.162, 2026-06-13):
//! - A single API request is written as 2–10 assistant lines (one per content
//!   block) that all repeat `message.usage` and share one `requestId`. Observed
//!   real ratios: 83 lines -> 26 requests; 642 -> 262. Accounting MUST dedup
//!   (CLAUDE.md §8.1) — that happens in `analysis::dedup`, not here; the adapter
//!   preserves the raw lines as events.
//! - `message.usage` keys: `input_tokens`, `output_tokens`,
//!   `cache_creation_input_tokens`, `cache_read_input_tokens`, plus a
//!   `cache_creation: { ephemeral_5m_input_tokens, ephemeral_1h_input_tokens }`
//!   breakdown (the TTLs are priced differently — see `pricing`).
//! - API-error lines have `model: "<synthetic>"` / `isApiErrorMessage: true` with
//!   zeroed usage that never hit the API; their usage is dropped.
//! - Sub-agent spawns are `tool_use` blocks named `Task` (legacy) or `Agent`
//!   (current), with `input.description` / `input.subagent_type`.
//! - `output_tokens` ALREADY includes extended-thinking tokens (VERIFIED on real
//!   v2.1.178 data: thinking-only requests report output far larger than the
//!   visible text alone) — never add an estimate on top, or `known_total`
//!   double-counts. Since v2.1.3xx `usage.output_tokens_details.thinking_tokens`
//!   reports that share exactly (VERIFIED 2026-12-09, v2.1.330: present on
//!   22,372 of 22,469 assistant lines, always ≤ `output_tokens`, and identical
//!   on every line of a request), so it is split out DISJOINTLY:
//!   `thinking = thinking_tokens`, `output = output_tokens − thinking_tokens`.
//!   Older lines lack it; their thinking stays inside `output` and is attributed
//!   from visible chars (often encrypted: `"thinking": ""` + `signature`),
//!   surfaced honestly, never guessed.
//! - Billing modes (VERIFIED present on v2.1.330 usage): `usage.speed`
//!   (`"standard"`; `"fast"` = Anthropic fast mode, priced from its own table)
//!   and `usage.inference_geo` (`"global"` / `"not_available"`; `"us"` = US-only
//!   inference, a published 1.1x). Non-standard modes are encoded as a model
//!   variant (`claude-opus-5-5[fast]`, see [`crate::pricing::with_variants`]) so
//!   they are priced correctly and show as their own model rows.
//! - `usage.iterations` held one `message` entry equal to the top-level usage
//!   on all 22,455 sampled lines. TODO(verify): advisor sub-inferences
//!   (`advisorModel` is set, but none were invoked in the sample) were never
//!   observed, so their accounting is unverified.
//! - Bookkeeping line types carrying no spend (VERIFIED on real files through
//!   v2.1.330) are ignored without counting as "skipped" so the skip stat means
//!   *unexpected* — see [`is_bookkeeping`].
//! - `attachment` lines (deferred-tool/skill listings, MCP instruction blocks,
//!   IDE/file context, reminders) carry no spend but ARE kept as
//!   `EventKind::Attachment` events — their category/size feed `analysis::context`
//!   (verified `attachment.type` ∈ {deferred_tools_delta, skill_listing,
//!   mcp_instructions_delta, task_reminder, file, …}).
//! - TODO(verify): compaction markers (`subtype: "compact_boundary"` system lines,
//!   `isCompactSummary` user lines) were not present in sampled files; the mapping
//!   below is best-effort from documentation.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::adapters::Adapter;
use crate::error::CoreError;
use crate::model::{Event, EventKind, Session, SessionRef, SubAgent, ToolCall, Usage};

/// Claude Code (`~/.claude`).
pub struct ClaudeCode;

/// Data root: `$CLAUDE_CONFIG_DIR` when set (Claude Code honors the same
/// variable; tests use it to point at fixtures), else `~/.claude` resolved via
/// the `directories` crate — never a hardcoded `~`.
fn claude_dir() -> Option<PathBuf> {
    match std::env::var("CLAUDE_CONFIG_DIR") {
        Ok(dir) if !dir.trim().is_empty() => Some(PathBuf::from(dir)),
        _ => directories::BaseDirs::new().map(|b| b.home_dir().join(".claude")),
    }
}

impl Adapter for ClaudeCode {
    fn id(&self) -> &'static str {
        "claude-code"
    }

    fn detect(&self) -> bool {
        claude_dir().is_some_and(|d| d.join("projects").is_dir())
    }

    fn discover(&self) -> anyhow::Result<Vec<SessionRef>> {
        let root = claude_dir()
            .ok_or_else(|| anyhow::anyhow!("could not determine the home directory"))?
            .join("projects");
        let mut refs = Vec::new();
        for entry in walkdir::WalkDir::new(&root).follow_links(false) {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    tracing::debug!("skipping unreadable directory entry: {e}");
                    continue;
                }
            };
            if !entry.file_type().is_file()
                || entry.path().extension().and_then(|x| x.to_str()) != Some("jsonl")
            {
                continue;
            }
            let meta = entry.metadata().ok();
            refs.push(SessionRef {
                path: entry.path().to_path_buf(),
                agent: self.id().to_string(),
                project: project_label(entry.path(), &root),
                size_bytes: meta.as_ref().map_or(0, |m| m.len()),
                modified: meta
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| jiff::Timestamp::try_from(t).ok()),
            });
        }
        refs.sort_by_key(|r| std::cmp::Reverse(r.modified));
        Ok(refs)
    }

    fn parse(&self, r: &SessionRef) -> anyhow::Result<Session> {
        let file = File::open(&r.path).map_err(|source| CoreError::Io {
            path: r.path.clone(),
            source,
        })?;

        let mut session = Session {
            id: session_id_for(&r.path),
            agent: self.id().to_string(),
            project: r.project.clone(),
            model: None,
            parent_session: parent_session_for(&r.path),
            started_at: None,
            ended_at: None,
            events: Vec::new(),
            sub_agents: Vec::new(),
            skipped_lines: 0,
        };
        // BTreeMap so model tie-breaking is deterministic.
        let mut model_counts: BTreeMap<String, u64> = BTreeMap::new();

        for (idx, line) in BufReader::new(file).lines().enumerate() {
            let line = match line {
                Ok(l) => l,
                Err(e) => {
                    session.skipped_lines += 1;
                    tracing::debug!("{}:{}: unreadable line: {e}", r.path.display(), idx + 1);
                    continue;
                }
            };
            if line.trim().is_empty() {
                continue;
            }
            let raw: RawLine = match serde_json::from_str(&line) {
                Ok(v) => v,
                Err(e) => {
                    session.skipped_lines += 1;
                    tracing::debug!("{}:{}: unparseable JSON: {e}", r.path.display(), idx + 1);
                    continue;
                }
            };
            match raw.kind.as_deref() {
                Some("assistant") => push_assistant(raw, &mut session, &mut model_counts),
                Some("user") => push_user(raw, &mut session),
                Some("system") => push_system(raw, &mut session),
                // Non-message context injected into the window — kept as Attachment
                // events for context-bloat attribution (deferred-tool/skill listings,
                // MCP instruction blocks, IDE/file context, reminders).
                Some("attachment") => push_attachment(raw, &mut session),
                Some(kind) if is_bookkeeping(kind) => {}
                other => {
                    session.skipped_lines += 1;
                    tracing::debug!(
                        "{}:{}: unknown line type {:?}",
                        r.path.display(),
                        idx + 1,
                        other
                    );
                }
            }
        }

        session.started_at = session.events.iter().filter_map(|e| e.ts).min();
        session.ended_at = session.events.iter().filter_map(|e| e.ts).max();
        session.model = model_counts
            .into_iter()
            .max_by_key(|(_, count)| *count)
            .map(|(model, _)| model);
        Ok(session)
    }
}

/// Line types that carry no token spend. VERIFIED in real files: v2.1.162 —
/// ai-title / custom-title (session titles), queue-operation, agent-name,
/// file-history-snapshot, mode, permission-mode, last-prompt; v2.1.330 —
/// api-request / api-request-blob / api-request-shape / api-request-route
/// (request bookkeeping; usage stays on the assistant line), cost-state
/// (Claude Code's own running cost tally), data-flow-records /
/// data-flow-incomplete, atis-latch, session-owner, file-history-delta,
/// tools-used, frame-link, derived-from, artifact-autoreact-ledger,
/// artifact-comment-monitor. `queued-message` / `progress` / `summary` are kept
/// from older builds defensively.
fn is_bookkeeping(kind: &str) -> bool {
    matches!(
        kind,
        "summary"
            | "mode"
            | "permission-mode"
            | "last-prompt"
            | "file-history-snapshot"
            | "file-history-delta"
            | "ai-title"
            | "custom-title"
            | "queue-operation"
            | "agent-name"
            | "queued-message"
            | "progress"
            | "api-request"
            | "api-request-blob"
            | "api-request-shape"
            | "api-request-route"
            | "cost-state"
            | "data-flow-records"
            | "data-flow-incomplete"
            | "atis-latch"
            | "session-owner"
            | "tools-used"
            | "frame-link"
            | "derived-from"
            | "artifact-autoreact-ledger"
            | "artifact-comment-monitor"
    )
}

/// `<root>/<project-dir>/...` -> the project dir name.
fn project_label(path: &Path, root: &Path) -> Option<String> {
    path.strip_prefix(root)
        .ok()?
        .components()
        .next()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
}

/// Session id = file stem (`<uuid>.jsonl`, or `agent-<id>.jsonl` for sub-agents).
fn session_id_for(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// `.../<parent-session-uuid>/subagents/<file>.jsonl` -> parent session uuid.
fn parent_session_for(path: &Path) -> Option<String> {
    let comps: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let pos = comps.iter().rposition(|c| c == "subagents")?;
    (pos > 0).then(|| comps[pos - 1].clone())
}

fn parse_ts(raw: &Option<String>) -> Option<jiff::Timestamp> {
    raw.as_deref().and_then(|t| t.parse().ok())
}

/// Display-only first non-empty line, capped at 80 chars.
fn snippet(text: &str) -> Option<String> {
    let first = text.lines().find(|l| !l.trim().is_empty())?;
    let s: String = first.trim().chars().take(80).collect();
    (!s.is_empty()).then_some(s)
}

fn push_assistant(raw: RawLine, session: &mut Session, model_counts: &mut BTreeMap<String, u64>) {
    let Some(msg) = raw.message else {
        session.skipped_lines += 1;
        return;
    };
    let ts = parse_ts(&raw.timestamp);
    let synthetic = raw.is_api_error || msg.model.as_deref() == Some("<synthetic>");
    // Non-standard billing modes become a model variant so they are priced from
    // their published rates and reported as their own rows.
    let model = match (&msg.model, &msg.usage) {
        (Some(m), Some(u)) if !synthetic => Some(crate::pricing::with_variants(
            m,
            u.speed.as_deref() == Some("fast"),
            u.inference_geo.as_deref() == Some("us"),
        )),
        (m, _) => m.clone(),
    };
    if let Some(m) = &model {
        if !synthetic {
            *model_counts.entry(m.clone()).or_default() += 1;
        }
    }

    let mut tool_calls = Vec::new();
    let mut spawns = Vec::new();
    let mut content_chars = 0u64;
    let mut thinking_chars = 0u64;
    let mut has_thinking = false;
    let mut summary = None;

    if let Some(blocks) = msg.content.as_array() {
        for block in blocks {
            match block.get("type").and_then(|t| t.as_str()) {
                Some("text") => {
                    let text = block.get("text").and_then(|t| t.as_str()).unwrap_or("");
                    content_chars += text.chars().count() as u64;
                    if summary.is_none() {
                        summary = snippet(text);
                    }
                }
                Some("thinking") => {
                    has_thinking = true;
                    let text = block.get("thinking").and_then(|t| t.as_str()).unwrap_or("");
                    let n = text.chars().count() as u64;
                    content_chars += n;
                    thinking_chars += n;
                }
                Some("redacted_thinking") => has_thinking = true,
                Some("tool_use") => {
                    let id = block
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let name = block
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                        .to_string();
                    let input_bytes = block.get("input").map_or(0, |i| i.to_string().len() as u64);
                    content_chars += input_bytes;
                    // `Task` (legacy) / `Agent` (current) tool = sub-agent spawn.
                    if name == "Task" || name == "Agent" {
                        spawns.push(SubAgent {
                            tool_call_id: id.clone(),
                            agent_type: block
                                .pointer("/input/subagent_type")
                                .and_then(|v| v.as_str())
                                .map(str::to_string),
                            description: block
                                .pointer("/input/description")
                                .and_then(|v| v.as_str())
                                .map(str::to_string),
                            ts,
                        });
                    }
                    tool_calls.push(ToolCall {
                        server: ToolCall::server_from_name(&name),
                        id,
                        name,
                        input_bytes,
                    });
                }
                _ => {}
            }
        }
    } else if let Some(text) = msg.content.as_str() {
        content_chars += text.chars().count() as u64;
        summary = snippet(text);
    }

    // API-error lines report zeroed usage for requests that never completed —
    // dropping it keeps "absence ≠ zero" honest (the spend is unknown, not 0).
    let usage = if synthetic {
        None
    } else {
        msg.usage.map(RawUsage::into_usage)
    };

    session.events.push(Event {
        kind: EventKind::Assistant,
        ts,
        request_id: raw.request_id,
        model,
        usage,
        tool_calls,
        sidechain: raw.is_sidechain,
        content_summary: summary,
        content_chars,
        thinking_chars,
        has_thinking,
        tool_use_id: None,
        attachment_kind: None,
        item_count: 0,
    });
    for spawn in spawns {
        session.events.push(Event {
            kind: EventKind::SubAgentSpawn,
            ts,
            request_id: None,
            model: None,
            usage: None,
            tool_calls: Vec::new(),
            sidechain: raw.is_sidechain,
            content_summary: spawn.description.clone(),
            content_chars: 0,
            thinking_chars: 0,
            has_thinking: false,
            tool_use_id: None,
            attachment_kind: None,
            item_count: 0,
        });
        session.sub_agents.push(spawn);
    }
}

fn push_user(raw: RawLine, session: &mut Session) {
    let ts = parse_ts(&raw.timestamp);
    let mut kind = if raw.is_compact_summary {
        EventKind::Compaction // TODO(verify): see module docs
    } else {
        EventKind::User
    };
    let mut summary = None;
    let mut content_chars = 0u64;
    // For tool-result lines: the id of the tool_use this answers, so the result's
    // weight can be attributed to the originating tool/MCP server (context attr.).
    let mut tool_use_id = None;

    match raw.message.as_ref().map(|m| &m.content) {
        Some(serde_json::Value::String(text)) => {
            content_chars = text.chars().count() as u64;
            summary = snippet(text);
        }
        Some(value @ serde_json::Value::Array(blocks)) => {
            let tool_result = blocks
                .iter()
                .find(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_result"));
            if let Some(tr) = tool_result {
                kind = EventKind::ToolResult;
                tool_use_id = tr
                    .get("tool_use_id")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                // Serialized result size = what this result weighs in the context
                // window (incl. base64 images) — input for context-bloat analysis.
                content_chars = value.to_string().len() as u64;
            } else {
                for block in blocks {
                    if let Some(text) = block.get("text").and_then(|t| t.as_str()) {
                        content_chars += text.chars().count() as u64;
                        if summary.is_none() {
                            summary = snippet(text);
                        }
                    }
                }
            }
        }
        _ => {}
    }

    session.events.push(Event {
        kind,
        ts,
        request_id: None,
        model: None,
        usage: None,
        tool_calls: Vec::new(),
        sidechain: raw.is_sidechain,
        content_summary: summary,
        content_chars,
        thinking_chars: 0,
        has_thinking: false,
        tool_use_id,
        attachment_kind: None,
        item_count: 0,
    });
}

fn push_system(raw: RawLine, session: &mut Session) {
    let kind = if raw.subtype.as_deref() == Some("compact_boundary") {
        EventKind::Compaction // TODO(verify): see module docs
    } else {
        EventKind::System
    };
    session.events.push(Event {
        kind,
        ts: parse_ts(&raw.timestamp),
        request_id: None,
        model: None,
        usage: None,
        tool_calls: Vec::new(),
        sidechain: raw.is_sidechain,
        content_summary: raw.content.as_deref().and_then(snippet),
        content_chars: raw
            .content
            .as_deref()
            .map_or(0, |c| c.chars().count() as u64),
        thinking_chars: 0,
        has_thinking: false,
        tool_use_id: None,
        attachment_kind: None,
        item_count: 0,
    });
}

/// `attachment` lines inject non-message content into the window (deferred-tool
/// listings, skill listings, MCP-server instruction blocks, IDE/file context,
/// reminders). They carry no token usage, but their *category*, *item count*, and
/// *byte weight* feed context-bloat attribution (`analysis::context`).
///
/// VERIFIED shapes (v2.1.x): `attachment.type` ∈ {deferred_tools_delta,
/// skill_listing, mcp_instructions_delta, task_reminder, file, opened_file_in_ide,
/// selected_lines_in_ide, queued_command, date_change, compact_file_reference, …}.
/// `addedNames`/`names` list the items; weight lives in `addedLines` (tool names),
/// `content` (skill listing) or `addedBlocks` (MCP instructions).
fn push_attachment(raw: RawLine, session: &mut Session) {
    let Some(att) = raw.attachment else {
        // Shape we don't recognize — count it so format drift stays visible.
        session.skipped_lines += 1;
        return;
    };
    // Named-item count: prefer the explicit list, fall back to skill count.
    let item_count = att
        .added_names
        .as_ref()
        .map(|v| v.len() as u64)
        .or_else(|| att.names.as_ref().map(|v| v.len() as u64))
        .or(att.skill_count)
        .unwrap_or(0);
    // Byte weight added to the window: whichever payload field is present.
    let content_chars = att
        .content
        .as_deref()
        .map_or(0, |c| c.chars().count() as u64)
        + att
            .added_lines
            .as_ref()
            .map_or(0, |v| v.iter().map(|s| s.chars().count() as u64).sum())
        + att
            .added_blocks
            .as_ref()
            .map_or(0, |b| b.to_string().chars().count() as u64);

    session.events.push(Event {
        kind: EventKind::Attachment,
        ts: parse_ts(&raw.timestamp),
        request_id: None,
        model: None,
        usage: None,
        tool_calls: Vec::new(),
        sidechain: raw.is_sidechain,
        content_summary: att.kind.clone(),
        content_chars,
        thinking_chars: 0,
        has_thinking: false,
        tool_use_id: None,
        attachment_kind: att.kind,
        item_count,
    });
}

// ---- raw line shapes (lenient: unknown fields ignored everywhere) ----

#[derive(Deserialize)]
struct RawLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    #[serde(rename = "isSidechain", default)]
    is_sidechain: bool,
    #[serde(rename = "isCompactSummary", default)]
    is_compact_summary: bool,
    #[serde(rename = "isApiErrorMessage", default)]
    is_api_error: bool,
    subtype: Option<String>,
    /// Top-level content on `system` lines.
    content: Option<String>,
    message: Option<RawMessage>,
    /// Payload on `attachment` lines.
    attachment: Option<RawAttachment>,
}

/// `attachment` line payload (lenient: fields vary by `type`).
#[derive(Deserialize)]
struct RawAttachment {
    #[serde(rename = "type")]
    kind: Option<String>,
    /// Names of items added (deferred tools, MCP servers); also `names` on some.
    #[serde(rename = "addedNames")]
    added_names: Option<Vec<serde_json::Value>>,
    names: Option<Vec<serde_json::Value>>,
    /// Per-item text (e.g. tool names) added to the window.
    #[serde(rename = "addedLines")]
    added_lines: Option<Vec<String>>,
    /// Skill-listing body text.
    content: Option<String>,
    /// Skill-listing item count.
    #[serde(rename = "skillCount")]
    skill_count: Option<u64>,
    /// MCP-server instruction blocks added to the window.
    #[serde(rename = "addedBlocks")]
    added_blocks: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct RawMessage {
    model: Option<String>,
    #[serde(default)]
    content: serde_json::Value,
    usage: Option<RawUsage>,
}

#[derive(Deserialize)]
struct RawUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation: Option<RawCacheCreation>,
    /// `{thinking_tokens}` — the thinking share of `output_tokens` (v2.1.3xx+).
    output_tokens_details: Option<RawOutputDetails>,
    /// `"standard"` / `"fast"` (Anthropic fast mode).
    speed: Option<String>,
    /// `"global"` / `"us"` (US-only inference, 1.1x) / `"not_available"`.
    inference_geo: Option<String>,
}

#[derive(Deserialize)]
struct RawCacheCreation {
    ephemeral_5m_input_tokens: Option<u64>,
    ephemeral_1h_input_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct RawOutputDetails {
    thinking_tokens: Option<u64>,
}

impl RawUsage {
    fn into_usage(self) -> Usage {
        // `output_tokens` ALREADY includes extended thinking (verified v2.1.178).
        // When the exact thinking share is reported, split it out disjointly so
        // `known_total` is unchanged and thinking is exact; otherwise leave
        // `thinking` unknown and attribute it from visible chars in
        // `analysis::dedup` (CLAUDE.md §8.2).
        let thinking = self
            .output_tokens_details
            .as_ref()
            .and_then(|d| d.thinking_tokens);
        let output = match (self.output_tokens, thinking) {
            (Some(out), Some(think)) => Some(out.saturating_sub(think)),
            (out, _) => out,
        };
        Usage {
            input: self.input_tokens,
            output,
            cache_creation: self.cache_creation_input_tokens,
            cache_creation_5m: self
                .cache_creation
                .as_ref()
                .and_then(|c| c.ephemeral_5m_input_tokens),
            cache_creation_1h: self
                .cache_creation
                .as_ref()
                .and_then(|c| c.ephemeral_1h_input_tokens),
            cache_read: self.cache_read_input_tokens,
            thinking: thinking.filter(|_| self.output_tokens.is_some()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_session_is_derived_from_subagents_path() {
        let p = Path::new("projects/F--demo/1111-2222/subagents/agent-abc.jsonl");
        assert_eq!(parent_session_for(p).as_deref(), Some("1111-2222"));
        let normal = Path::new("projects/F--demo/1111-2222.jsonl");
        assert_eq!(parent_session_for(normal), None);
    }

    #[test]
    fn legacy_task_tool_counts_as_spawn() {
        // Same branch handles "Task" and "Agent"; cover the legacy name here since
        // fixtures use the current one.
        let line = r#"{"type":"assistant","timestamp":"2026-06-01T10:00:00Z","requestId":"req_t","message":{"role":"assistant","model":"claude-sonnet-4-5","content":[{"type":"tool_use","id":"t1","name":"Task","input":{"description":"d","prompt":"p","subagent_type":"general-purpose"}}],"usage":{"input_tokens":10,"output_tokens":5}}}"#;
        let raw: RawLine = serde_json::from_str(line).unwrap();
        let mut session = Session {
            id: "s".into(),
            agent: "claude-code".into(),
            project: None,
            model: None,
            parent_session: None,
            started_at: None,
            ended_at: None,
            events: Vec::new(),
            sub_agents: Vec::new(),
            skipped_lines: 0,
        };
        push_assistant(raw, &mut session, &mut BTreeMap::new());
        assert_eq!(session.sub_agents.len(), 1);
        assert_eq!(
            session.sub_agents[0].agent_type.as_deref(),
            Some("general-purpose")
        );
        assert_eq!(session.events.len(), 2, "assistant event + spawn event");
        assert_eq!(session.events[1].kind, EventKind::SubAgentSpawn);
    }

    fn empty_session() -> Session {
        Session {
            id: "s".into(),
            agent: "claude-code".into(),
            project: None,
            model: None,
            parent_session: None,
            started_at: None,
            ended_at: None,
            events: Vec::new(),
            sub_agents: Vec::new(),
            skipped_lines: 0,
        }
    }

    fn assistant_with_usage(usage: &str) -> Event {
        let line = format!(
            r#"{{"type":"assistant","timestamp":"2026-12-01T10:00:00Z","requestId":"req_1","message":{{"role":"assistant","model":"claude-opus-5-5","content":[{{"type":"thinking","thinking":"","signature":"x"}}],"usage":{usage}}}}}"#
        );
        let raw: RawLine = serde_json::from_str(&line).unwrap();
        let mut session = empty_session();
        push_assistant(raw, &mut session, &mut BTreeMap::new());
        session.events.remove(0)
    }

    /// v2.1.3xx reports the thinking share of output exactly: it is split out
    /// disjointly, so the request total is unchanged.
    #[test]
    fn reported_thinking_tokens_split_out_of_output() {
        let event = assistant_with_usage(
            r#"{"input_tokens":2,"output_tokens":268,"cache_creation_input_tokens":100,"cache_read_input_tokens":0,"output_tokens_details":{"thinking_tokens":202},"speed":"standard","inference_geo":"global"}"#,
        );
        let usage = event.usage.unwrap();
        assert_eq!(usage.output, Some(66));
        assert_eq!(usage.thinking, Some(202));
        assert_eq!(usage.known_total(), 2 + 268 + 100, "total unchanged");
        assert_eq!(event.model.as_deref(), Some("claude-opus-5-5"));

        // Older lines without the field: thinking stays inside output.
        let old = assistant_with_usage(r#"{"input_tokens":2,"output_tokens":268}"#);
        let usage = old.usage.unwrap();
        assert_eq!((usage.output, usage.thinking), (Some(268), None));
    }

    /// Fast mode and US-only inference become model variants priced from the
    /// published tables.
    #[test]
    fn billing_modes_become_model_variants() {
        let fast = assistant_with_usage(r#"{"input_tokens":1,"output_tokens":1,"speed":"fast"}"#);
        assert_eq!(fast.model.as_deref(), Some("claude-opus-5-5[fast]"));
        let us =
            assistant_with_usage(r#"{"input_tokens":1,"output_tokens":1,"inference_geo":"us"}"#);
        assert_eq!(us.model.as_deref(), Some("claude-opus-5-5[us]"));
        let both = assistant_with_usage(
            r#"{"input_tokens":1,"output_tokens":1,"speed":"fast","inference_geo":"us"}"#,
        );
        assert_eq!(both.model.as_deref(), Some("claude-opus-5-5[fast,us]"));
        assert!(crate::pricing::lookup("claude-opus-5-5[fast,us]").is_some());
    }

    #[test]
    fn current_bookkeeping_lines_are_recognized() {
        for kind in [
            "api-request",
            "cost-state",
            "data-flow-records",
            "tools-used",
        ] {
            assert!(is_bookkeeping(kind), "{kind}");
        }
        assert!(!is_bookkeeping("assistant"));
        assert!(!is_bookkeeping("brand-new-line-type"));
    }
}
