//! Codex CLI adapter — "new"-generation rollout schema (Codex >= 0.44), including
//! the compressed, multi-agent format written by current builds.
//!
//! Reads `~/.codex/sessions/YYYY/MM/DD/rollout-<ts>-<uuid>.jsonl` and
//! `~/.codex/archived_sessions/` (READ-ONLY) — plain `.jsonl` AND zstd-compressed
//! `.jsonl.zst` (VERIFIED 2026-12-09: current Codex compresses cold rollouts;
//! 348 of 349 rollouts on the sampled machine were `.jsonl.zst`, only the
//! active one was plain). `$CODEX_HOME` overrides the `~/.codex` root and may be
//! a comma-separated list of roots (we scan all).
//!
//! Schema. Every line is `{"timestamp", "type", "payload"}` (current builds add
//! an `ordinal` and sometimes a `metadata` object):
//! - `session_meta` — `payload.{id, session_id, cwd, source, parent_thread_id,
//!   forked_from_id, …}`. `id` is this thread (also in the file name);
//!   `session_id` is the ROOT thread, so for sub-agents it names the session the
//!   spend is attributed to (VERIFIED on 245 sub-agent rollouts, incl. depth 2,
//!   and `session_id == id` on every top-level rollout).
//! - `turn_context` — `payload.model` (e.g. `"gpt-6.1-sol"`): the model in effect
//!   for the following requests.
//! - `response_item` — `payload.type` ∈ {`message`, `reasoning`, `function_call`
//!   (MCP tools as `namespace: "mcp__<server>"` + bare `name`, or the older
//!   flat `mcp__<server>__<tool>` name), `custom_tool_call` (freeform tools such
//!   as `exec`), …}.
//! - `event_msg` — `payload.type` ∈ {`task_started`, `token_count`,
//!   `item_completed`, `context_compacted` (older builds), …}.
//! - `token_usage_record` — `payload.{response_id, usage, turn_token_usage,
//!   thread_token_usage, model?}` (current builds).
//! - `compacted` — a context compaction (current builds).
//! - `inter_agent_communication_metadata` — a message between agents; in a
//!   forked sub-agent the first one marks where its own work begins.
//! - `world_state`, `retained_context` — context bookkeeping, no spend.
//!
//! USAGE ACCOUNTING (the Codex analog of CLAUDE.md §8.1). One billable request
//! may be reported up to three times, so each is counted exactly once:
//! 1. `token_usage_record.usage` is the per-response delta, keyed by
//!    `response_id` (a repeated id counts once).
//! 2. `token_count.info.last_token_usage` is the per-request delta;
//!    `info.total_token_usage` is CUMULATIVE and is never summed (~100x
//!    overcount). A `token_count` is dropped when its cumulative equals the
//!    previous `token_count`'s — the same request re-announced (VERIFIED: 205
//!    re-emissions across 143 rollouts, up to a 1.9x overcount in one session
//!    when summed naively) — or when it mirrors the `token_usage_record`
//!    written just before it (VERIFIED: 13,374 record → token_count pairs
//!    carrying identical deltas). A record with no mirror is a
//!    context-compaction request, which only the record ledger reports
//!    (VERIFIED: 61 records, each followed by `compacted`).
//! 3. A FORKED sub-agent rollout (`forked_from_id` + `parent_thread_id`) starts
//!    by replaying the parent's history — messages, tool calls, usage, and
//!    compactions, re-stamped to the fork instant — up to its first
//!    `inter_agent_communication_metadata` line (VERIFIED on all 94 forked
//!    rollouts). That prefix is the parent's, already counted in the parent's
//!    rollout, so it is skipped (the cumulative baseline is still tracked so the
//!    first own `token_count` is not mistaken for new spend).
//!
//! Each counted request becomes one [`EventKind::Assistant`] event carrying the
//! delta mapped DISJOINTLY into [`Usage`] (see [`map_usage`]), so summing
//! `known_total()` reconstructs Codex's own cumulative total.
//!
//! Sub-agent rollouts are attributed to their root session via
//! [`Session::parent_session`] (§8.3); `Session::id` is the thread id.
//!
//! Public OpenAI model IDs present in the embedded snapshot are priced; private
//! product aliases (e.g. `codex-auto-review`) remain visibly unpriced (§8.7).

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use ruzstd::decoding::errors::{FrameDecoderError, ReadFrameHeaderError};
use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};
use serde::Deserialize;

use crate::adapters::Adapter;
use crate::error::CoreError;
use crate::model::{Event, EventKind, Session, SessionRef, ToolCall, Usage};

/// Codex CLI (`~/.codex`).
pub struct Codex;

/// Data roots: `$CODEX_HOME` when set (comma-separated list honored), else
/// `~/.codex` resolved via the `directories` crate — never a hardcoded `~`.
/// Tests point `CODEX_HOME` at the fixtures dir.
fn codex_roots() -> Vec<PathBuf> {
    match std::env::var("CODEX_HOME") {
        Ok(val) if !val.trim().is_empty() => val
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect(),
        _ => directories::BaseDirs::new()
            .map(|b| vec![b.home_dir().join(".codex")])
            .unwrap_or_default(),
    }
}

/// The two transcript directories under a Codex root.
fn session_dirs(root: &Path) -> [PathBuf; 2] {
    [root.join("sessions"), root.join("archived_sessions")]
}

/// A rollout file, plain or zstd-compressed.
fn rollout_stem(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?;
    name.strip_suffix(".jsonl.zst")
        .or_else(|| name.strip_suffix(".jsonl"))
}

fn is_compressed(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".zst"))
}

impl Adapter for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn detect(&self) -> bool {
        codex_roots()
            .iter()
            .any(|r| session_dirs(r).iter().any(|d| d.is_dir()))
    }

    fn discover(&self) -> anyhow::Result<Vec<SessionRef>> {
        let roots = codex_roots();
        if roots.is_empty() {
            anyhow::bail!("could not determine the home directory (set CODEX_HOME)");
        }
        // Keyed by directory + rollout stem: while Codex compresses a rollout the
        // plain and `.zst` copies can briefly coexist, and the same session must
        // never be counted twice. The most recently modified copy wins.
        let mut by_stem: BTreeMap<(PathBuf, String), SessionRef> = BTreeMap::new();
        for root in &roots {
            for dir in session_dirs(root) {
                if !dir.is_dir() {
                    continue;
                }
                for entry in walkdir::WalkDir::new(&dir).follow_links(false) {
                    let entry = match entry {
                        Ok(e) => e,
                        Err(e) => {
                            tracing::debug!("skipping unreadable directory entry: {e}");
                            continue;
                        }
                    };
                    let path = entry.path();
                    let Some(stem) = rollout_stem(path).filter(|_| entry.file_type().is_file())
                    else {
                        continue;
                    };
                    let meta = entry.metadata().ok();
                    let candidate = SessionRef {
                        path: path.to_path_buf(),
                        agent: self.id().to_string(),
                        // Project filled in from `session_meta.cwd` at parse time;
                        // the on-disk path carries only date buckets, not the cwd.
                        project: None,
                        size_bytes: meta.as_ref().map_or(0, |m| m.len()),
                        modified: meta
                            .and_then(|m| m.modified().ok())
                            .and_then(|t| jiff::Timestamp::try_from(t).ok()),
                    };
                    let key = (
                        path.parent().map(Path::to_path_buf).unwrap_or_default(),
                        stem.to_string(),
                    );
                    match by_stem.get(&key) {
                        Some(existing) if existing.modified >= candidate.modified => {}
                        _ => {
                            by_stem.insert(key, candidate);
                        }
                    }
                }
            }
        }
        let mut refs: Vec<SessionRef> = by_stem.into_values().collect();
        refs.sort_by_key(|r| std::cmp::Reverse(r.modified));
        Ok(refs)
    }

    fn parse(&self, r: &SessionRef) -> anyhow::Result<Session> {
        let io_err = |source| CoreError::Io {
            path: r.path.clone(),
            source,
        };
        let mut reader = open_rollout(&r.path).map_err(io_err)?;

        let mut session = Session {
            id: fallback_session_id(&r.path),
            agent: self.id().to_string(),
            project: r.project.clone(),
            model: None,
            parent_session: None,
            started_at: None,
            ended_at: None,
            events: Vec::new(),
            sub_agents: Vec::new(),
            skipped_lines: 0,
        };
        let mut state = ParseState::default();

        let mut buf = Vec::new();
        let mut line_no = 0usize;
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => {
                    // A read/decompression error ends the stream (it would repeat
                    // forever otherwise); what was parsed so far is kept.
                    session.skipped_lines += 1;
                    tracing::debug!("{}: unreadable after line {line_no}: {e}", r.path.display());
                    break;
                }
            }
            line_no += 1;
            let Ok(line) = std::str::from_utf8(&buf) else {
                session.skipped_lines += 1;
                tracing::debug!("{}:{line_no}: invalid UTF-8", r.path.display());
                continue;
            };
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<RawLine>(line) {
                Ok(raw) => state.apply(raw, &mut session),
                Err(e) => {
                    session.skipped_lines += 1;
                    tracing::debug!("{}:{line_no}: unparseable JSON: {e}", r.path.display());
                }
            }
        }
        state.finish(&mut session);
        Ok(session)
    }
}

/// Open a rollout for line-oriented reading, transparently decompressing
/// `.jsonl.zst` files (all frames, pure-Rust decoder).
fn open_rollout(path: &Path) -> io::Result<Box<dyn BufRead>> {
    let file = BufReader::new(File::open(path)?);
    if is_compressed(path) {
        Ok(Box::new(BufReader::new(ZstdReader::new(file)?)))
    } else {
        Ok(Box::new(file))
    }
}

/// `io::Read` over every frame of a zstd stream. `ruzstd`'s own streaming
/// decoder stops after the first frame; concatenated frames are valid zstd, so
/// this keeps decoding until the input ends (skippable frames are skipped).
struct ZstdReader<R: Read> {
    source: R,
    frame: FrameDecoder,
    done: bool,
}

impl<R: Read> ZstdReader<R> {
    fn new(mut source: R) -> io::Result<Self> {
        let mut frame = FrameDecoder::new();
        let mut reader_done = false;
        // The first frame may itself be skippable; loop until a data frame.
        loop {
            match frame.init(&mut source) {
                Ok(()) => break,
                Err(e) => match next_frame_action(e, &mut source)? {
                    FrameAction::Retry => continue,
                    FrameAction::End => {
                        reader_done = true;
                        break;
                    }
                },
            }
        }
        Ok(Self {
            source,
            frame,
            done: reader_done,
        })
    }
}

enum FrameAction {
    Retry,
    End,
}

/// What to do after a frame header could not be started: skip a skippable
/// frame, stop cleanly at end of input, or surface a real decoding error.
fn next_frame_action(e: FrameDecoderError, source: &mut impl Read) -> io::Result<FrameAction> {
    match e {
        FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::MagicNumberReadError(
            err,
        )) if err.kind() == io::ErrorKind::UnexpectedEof => Ok(FrameAction::End),
        FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame {
            length, ..
        }) => {
            let skipped = io::copy(&mut source.take(u64::from(length)), &mut io::sink())?;
            if skipped < u64::from(length) {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated skippable zstd frame",
                ));
            }
            Ok(FrameAction::Retry)
        }
        other => Err(io::Error::other(other)),
    }
}

impl<R: Read> Read for ZstdReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if self.done {
                return Ok(0);
            }
            if self.frame.can_collect() > 0 {
                return self.frame.read(buf);
            }
            if !self.frame.is_finished() {
                self.frame
                    .decode_blocks(&mut self.source, BlockDecodingStrategy::UptoBlocks(1))
                    .map_err(io::Error::other)?;
                continue;
            }
            // Current frame fully drained: start the next one, if any.
            match self.frame.reset(&mut self.source) {
                Ok(()) => {}
                Err(e) => match next_frame_action(e, &mut self.source)? {
                    FrameAction::Retry => {}
                    FrameAction::End => self.done = true,
                },
            }
        }
    }
}

/// Session id before `session_meta` is seen: the rollout stem.
fn fallback_session_id(path: &Path) -> String {
    rollout_stem(path)
        .map(str::to_string)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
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

/// Join the `content:[{type,text}]` array of a `message` payload into plain text.
fn message_text(content: &serde_json::Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_string();
    }
    let Some(blocks) = content.as_array() else {
        return String::new();
    };
    let mut out = String::new();
    for block in blocks {
        if let Some(text) = block.get("text").and_then(|t| t.as_str()) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(text);
        }
    }
    out
}

/// A bare event of `kind` at `ts`; callers fill in what they carry.
fn base_event(kind: EventKind, ts: Option<jiff::Timestamp>) -> Event {
    Event {
        kind,
        ts,
        request_id: None,
        model: None,
        usage: None,
        tool_calls: Vec::new(),
        sidechain: false,
        content_summary: None,
        content_chars: 0,
        thinking_chars: 0,
        has_thinking: false,
        tool_use_id: None,
        attachment_kind: None,
        item_count: 0,
    }
}

/// A usage delta reduced to comparable numbers (for re-emission / mirror checks).
type UsageKey = [u64; 6];

fn usage_key(u: &RawTokenUsage) -> UsageKey {
    [
        u.input_tokens.unwrap_or(0),
        u.cached_input_tokens.unwrap_or(0),
        u.cache_write_input_tokens.unwrap_or(0),
        u.output_tokens.unwrap_or(0),
        u.reasoning_output_tokens.unwrap_or(0),
        u.total_tokens.unwrap_or(0),
    ]
}

/// Streaming parse state for one rollout (see the module docs for the rules).
#[derive(Default)]
struct ParseState {
    /// Model in effect, learned from turn_context; each counted request is
    /// tagged with it unless its record names a model.
    current_model: Option<String>,
    /// Requests per model, for the session's headline model (BTreeMap: a
    /// deterministic tie-break).
    model_counts: BTreeMap<String, u64>,
    /// The rollout's own `session_meta` (its first) has been applied. Later
    /// `session_meta` lines are the parent's, replayed inside a forked prefix
    /// (VERIFIED: 41 such lines, all before the boundary, all another thread's id).
    meta_seen: bool,
    /// Forked sub-agent still inside the replayed parent history.
    in_inherited_prefix: bool,
    /// `response_id`s already counted.
    seen_responses: HashSet<String>,
    /// Cumulative total of the previous `token_count`, for re-emission checks.
    prev_cumulative: Option<UsageKey>,
    /// Delta of the last `token_usage_record` not yet mirrored by a token_count.
    pending_mirror: Option<UsageKey>,
    /// Compactions reported as `compacted` lines (current builds).
    compacted_lines: u64,
    /// Indices of events derived from `event_msg/context_compacted` (older
    /// builds), dropped if the same session also wrote `compacted` lines.
    legacy_compaction_events: Vec<usize>,
}

impl ParseState {
    fn apply(&mut self, raw: RawLine, session: &mut Session) {
        let ts = parse_ts(&raw.timestamp);
        match raw.kind.as_deref() {
            Some("session_meta") => self.apply_session_meta(&raw.payload, session),
            Some("turn_context") => {
                if let Some(model) = raw.payload.model.as_deref().filter(|m| !m.is_empty()) {
                    self.current_model = Some(model.to_string());
                }
            }
            Some("inter_agent_communication_metadata") => self.in_inherited_prefix = false,
            Some("token_usage_record") => self.apply_usage_record(&raw.payload, ts, session),
            Some("event_msg") => self.apply_event_msg(&raw.payload, ts, session),
            Some("response_item") if !self.in_inherited_prefix => {
                push_response_item(&raw.payload, ts, session)
            }
            Some("compacted") if !self.in_inherited_prefix => {
                self.compacted_lines += 1;
                let mut event = base_event(EventKind::Compaction, ts);
                event.content_summary = Some("context compacted".to_string());
                session.events.push(event);
            }
            // Recognized lines with no spend (or replayed parent history inside a
            // forked prefix) — not "skipped", so that stat means *unexpected*.
            Some("response_item" | "compacted" | "world_state" | "retained_context") => {}
            other => {
                session.skipped_lines += 1;
                tracing::debug!("unknown Codex line type {other:?}");
            }
        }
    }

    /// `session_meta` carries the thread id, the root session (sub-agents), the
    /// cwd (project), and whether this rollout replays a parent's history. Only
    /// the FIRST one describes this rollout; later ones are replayed history.
    fn apply_session_meta(&mut self, p: &RawPayload, session: &mut Session) {
        if self.meta_seen {
            return;
        }
        self.meta_seen = true;
        if let Some(id) = p.id.as_deref().filter(|s| !s.is_empty()) {
            session.id = id.to_string();
            // Root attribution (§8.3): `session_id` names the root thread when it
            // differs from this one; fall back to the direct parent.
            let root = p
                .session_id
                .as_deref()
                .filter(|s| !s.is_empty() && *s != id)
                .or(p.parent_thread_id.as_deref().filter(|s| !s.is_empty()));
            session.parent_session = root.map(str::to_string);
        }
        // Only a forked SUB-AGENT has a verified boundary (its first inter-agent
        // message). TODO(verify): a user-forked top-level thread was not present
        // on the sampled machine, so its replay (if any) is not skipped.
        if p.forked_from_id.is_some() && p.parent_thread_id.is_some() {
            self.in_inherited_prefix = true;
        }
        if session.project.is_none() {
            if let Some(cwd) = p.cwd.as_deref().filter(|c| !c.is_empty()) {
                session.project = Some(cwd.to_string());
            }
        }
        // session_meta has no `model` field on the generations seen; turn_context
        // does. Read it defensively in case a future generation moves it here.
        if self.current_model.is_none() {
            if let Some(model) = p.model.as_deref().filter(|m| !m.is_empty()) {
                self.current_model = Some(model.to_string());
            }
        }
    }

    /// One `token_usage_record`: counted once per `response_id`.
    fn apply_usage_record(
        &mut self,
        p: &RawPayload,
        ts: Option<jiff::Timestamp>,
        session: &mut Session,
    ) {
        let Some(usage) = p.usage.as_ref() else {
            return;
        };
        self.pending_mirror = Some(usage_key(usage));
        if let Some(id) = p.response_id.as_deref() {
            if !self.seen_responses.insert(id.to_string()) {
                return; // the same response recorded twice
            }
        }
        if self.in_inherited_prefix {
            return; // the parent's request, counted in the parent's rollout
        }
        let model = p
            .model
            .clone()
            .filter(|m| !m.is_empty())
            .or_else(|| self.current_model.clone());
        self.push_usage(session, usage, ts, model, p.response_id.clone());
    }

    /// Map an `event_msg`. The billable one is `token_count` (deduplicated, see
    /// module docs); `context_compacted` → Compaction on older builds; tool ends
    /// → tool-call events; the rest are control-flow markers.
    fn apply_event_msg(
        &mut self,
        p: &RawPayload,
        ts: Option<jiff::Timestamp>,
        session: &mut Session,
    ) {
        match p.item_type.as_deref() {
            Some("token_count") => self.apply_token_count(p, ts, session),
            Some("context_compacted") if !self.in_inherited_prefix => {
                self.legacy_compaction_events.push(session.events.len());
                let mut event = base_event(EventKind::Compaction, ts);
                event.content_summary = Some("context compacted".to_string());
                session.events.push(event);
            }
            // A completed MCP tool call reported as an event_msg. We synthesize a
            // ToolCall event so tool + MCP-server attribution sees it even when
            // the matching `response_item` function_call was absent.
            Some("mcp_tool_call_end") if !self.in_inherited_prefix => {
                if let Some(call) = mcp_tool_call(p) {
                    let mut event = base_event(EventKind::ToolCall, ts);
                    event.tool_calls = vec![call];
                    session.events.push(event);
                }
            }
            // Control-flow / progress markers with no token spend (task_started,
            // task_complete, item_completed, user_message, agent_message, …).
            _ => {}
        }
    }

    fn apply_token_count(
        &mut self,
        p: &RawPayload,
        ts: Option<jiff::Timestamp>,
        session: &mut Session,
    ) {
        let Some(info) = p.info.as_ref() else {
            // Rate-limit-only token_count: no usage to attribute.
            return;
        };
        let Some(last) = info.last_token_usage.as_ref() else {
            return;
        };
        let cumulative = info.total_token_usage.as_ref().map(usage_key);
        let last_key = usage_key(last);
        // (a) Re-emission: the cumulative did not move, so no new request.
        let reemitted = cumulative.is_some() && cumulative == self.prev_cumulative;
        if cumulative.is_some() {
            self.prev_cumulative = cumulative;
        }
        if reemitted {
            return;
        }
        // (b) Mirror of the usage record just counted.
        if self.pending_mirror.take() == Some(last_key) {
            return;
        }
        if self.in_inherited_prefix {
            return;
        }
        let model = self.current_model.clone();
        self.push_usage(session, last, ts, model, None);
    }

    fn push_usage(
        &mut self,
        session: &mut Session,
        delta: &RawTokenUsage,
        ts: Option<jiff::Timestamp>,
        model: Option<String>,
        request_id: Option<String>,
    ) {
        if let Some(m) = &model {
            *self.model_counts.entry(m.clone()).or_default() += 1;
        }
        let mut event = base_event(EventKind::Assistant, ts);
        event.request_id = request_id;
        event.model = model;
        event.usage = Some(map_usage(delta));
        event.has_thinking = delta.reasoning_output_tokens.unwrap_or(0) > 0;
        session.events.push(event);
    }

    fn finish(mut self, session: &mut Session) {
        // Current builds report a compaction as a `compacted` line; when a
        // session has those, older-style `context_compacted` markers would count
        // the same compaction twice.
        if self.compacted_lines > 0 {
            for idx in self.legacy_compaction_events.into_iter().rev() {
                session.events.remove(idx);
            }
        }
        session.started_at = session.events.iter().filter_map(|e| e.ts).min();
        session.ended_at = session.events.iter().filter_map(|e| e.ts).max();
        // Prefer the most-used model among counted requests; fall back to the
        // last model context if no usage was ever reported.
        session.model = std::mem::take(&mut self.model_counts)
            .into_iter()
            .max_by_key(|(_, count)| *count)
            .map(|(model, _)| model)
            .or(self.current_model);
    }
}

/// Map a `response_item` to an event. `message` → User/Assistant text (content
/// chars for summaries); `function_call` / `custom_tool_call` → a ToolCall.
/// `reasoning`, tool outputs and other shapes carry no billable usage (usage is
/// reported separately) — we keep them out of the spend path and don't count
/// them as skipped.
fn push_response_item(p: &RawPayload, ts: Option<jiff::Timestamp>, session: &mut Session) {
    match p.item_type.as_deref() {
        Some("message") => {
            let text = message_text(&p.content);
            let kind = match p.role.as_deref() {
                Some("assistant") => EventKind::Assistant,
                // user / tool / developer / unknown → treat as user-side input.
                _ => EventKind::User,
            };
            let mut event = base_event(kind, ts);
            event.content_summary = snippet(&text);
            event.content_chars = text.chars().count() as u64;
            session.events.push(event);
        }
        Some("function_call" | "custom_tool_call") => {
            let name = tool_name(p);
            let input_bytes = p
                .arguments
                .as_deref()
                .or(p.input.as_deref())
                .map_or(0, |a| a.chars().count() as u64);
            let mut event = base_event(EventKind::ToolCall, ts);
            event.content_chars = input_bytes;
            event.tool_calls = vec![ToolCall {
                server: ToolCall::server_from_name(&name),
                id: p.call_id.clone().unwrap_or_default(),
                name,
                input_bytes,
            }];
            session.events.push(event);
        }
        _ => {}
    }
}

/// Canonical tool name. Current builds split MCP tools into
/// `namespace: "mcp__<server>"` + `name: "<tool>"`; rejoin them as
/// `mcp__<server>__<tool>` so [`ToolCall::server_from_name`] attributes the MCP
/// server. Other namespaces (built-ins) keep the bare name.
fn tool_name(p: &RawPayload) -> String {
    let name = p.name.clone().unwrap_or_else(|| "unknown".to_string());
    match p.namespace.as_deref() {
        Some(ns) if ns.starts_with("mcp__") && !name.starts_with("mcp__") => {
            format!("{ns}__{name}")
        }
        _ => name,
    }
}

/// Build a `ToolCall` from an `mcp_tool_call_end` event. Prefers the explicit
/// `invocation.{server,tool}`, falling back to a flat `tool` name; reconstructs
/// the canonical `mcp__server__tool` name so [`ToolCall::server_from_name`]
/// attributes it to the right MCP server.
fn mcp_tool_call(p: &RawPayload) -> Option<ToolCall> {
    let inv = p.invocation.as_ref();
    let server = inv.and_then(|i| i.server.clone());
    let tool = inv.and_then(|i| i.tool.clone()).or_else(|| p.tool.clone());
    let name = match (&server, &tool) {
        (Some(s), Some(t)) => format!("mcp__{s}__{t}"),
        (None, Some(t)) => t.clone(),
        _ => return None,
    };
    Some(ToolCall {
        server: server.or_else(|| ToolCall::server_from_name(&name)),
        id: p.call_id.clone().unwrap_or_default(),
        name,
        input_bytes: 0,
    })
}

/// Map a Codex per-request delta (`last_token_usage` / record `usage`)
/// DISJOINTLY into [`Usage`] so `known_total()` equals its `total_tokens` and
/// summing per-request totals reconstructs the cumulative `total_tokens`.
///
/// OpenAI convention: `cached_input_tokens` and `cache_write_input_tokens` are
/// disjoint subsets of `input_tokens`; `reasoning_output_tokens ⊆
/// output_tokens`; and `total_tokens == input_tokens + output_tokens` (VERIFIED
/// again 2026-12-09 on 22,756 events; newer builds state it explicitly with
/// `last_usage_includes_reasoning: true`). We therefore split the overlapping
/// subsets out so nothing is double counted:
///   - `cache_read = cached_input_tokens`
///   - `cache_creation = cache_write_input_tokens`
///   - `input      = input_tokens − cached − cache_write`   (saturating)
///   - `thinking   = reasoning_output_tokens`
///   - `output     = output_tokens − reasoning_output_tokens` (saturating)
///
/// `saturating_sub` guards the (schema-violating but possible) underflow so we
/// never panic on bad data — CLAUDE.md §9.
fn map_usage(last: &RawTokenUsage) -> Usage {
    let cached = last.cached_input_tokens.unwrap_or(0);
    let cache_write = last.cache_write_input_tokens.unwrap_or(0);
    let reasoning = last.reasoning_output_tokens.unwrap_or(0);
    Usage {
        input: last
            .input_tokens
            .map(|i| i.saturating_sub(cached).saturating_sub(cache_write)),
        output: last.output_tokens.map(|o| o.saturating_sub(reasoning)),
        cache_creation: last.cache_write_input_tokens,
        cache_creation_5m: None,
        cache_creation_1h: None,
        cache_read: last.cached_input_tokens,
        thinking: last.reasoning_output_tokens,
    }
}

// ---- raw line shapes (lenient: unknown fields ignored everywhere) ----

#[derive(Deserialize)]
struct RawLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    #[serde(default)]
    payload: RawPayload,
}

/// One `payload` object. Codex overloads this across every `type`, so all fields
/// are optional and we read only the ones relevant to the line's `type`.
#[derive(Deserialize, Default)]
struct RawPayload {
    /// Inner discriminator on `response_item` / `event_msg` lines.
    #[serde(rename = "type")]
    item_type: Option<String>,
    /// `session_meta.id` — this thread.
    id: Option<String>,
    /// `session_meta.session_id` — the root thread (== `id` at top level).
    session_id: Option<String>,
    /// `session_meta.parent_thread_id` — the spawning thread (sub-agents).
    parent_thread_id: Option<String>,
    /// `session_meta.forked_from_id` — present when history was replayed.
    forked_from_id: Option<String>,
    /// `session_meta.cwd` / `turn_context.cwd` — the project working directory.
    cwd: Option<String>,
    /// `turn_context.model` / `token_usage_record.model` (and defensively any
    /// future `session_meta.model`).
    model: Option<String>,
    /// `message.role` (user / assistant / …).
    role: Option<String>,
    /// `message.content` — string or `[{type,text}]`.
    #[serde(default)]
    content: serde_json::Value,
    /// `function_call.name` / `custom_tool_call.name`.
    name: Option<String>,
    /// `function_call.namespace` (e.g. `mcp__<server>` on current builds).
    namespace: Option<String>,
    /// `function_call.arguments` (serialized JSON string).
    arguments: Option<String>,
    /// `custom_tool_call.input` (freeform tool input).
    input: Option<String>,
    /// `function_call.call_id` / `*_tool_call_end.call_id`.
    call_id: Option<String>,
    /// `token_count.info`.
    info: Option<RawTokenInfo>,
    /// `token_usage_record.response_id`.
    response_id: Option<String>,
    /// `token_usage_record.usage` — the per-response delta.
    usage: Option<RawTokenUsage>,
    /// `mcp_tool_call_end.invocation`.
    invocation: Option<RawInvocation>,
    /// Flat `tool` name fallback on some tool-end events.
    tool: Option<String>,
}

/// `token_count.info`.
#[derive(Deserialize)]
struct RawTokenInfo {
    /// Cumulative, monotonic — NOT summed (would overcount ~100x). Compared
    /// between events to drop re-emissions.
    total_token_usage: Option<RawTokenUsage>,
    /// Per-request delta — the value we map into [`Usage`].
    last_token_usage: Option<RawTokenUsage>,
}

/// A Codex token-usage block (OpenAI convention; see [`map_usage`]).
#[derive(Deserialize)]
struct RawTokenUsage {
    input_tokens: Option<u64>,
    cached_input_tokens: Option<u64>,
    cache_write_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    reasoning_output_tokens: Option<u64>,
    total_tokens: Option<u64>,
}

/// `mcp_tool_call_end.invocation` — server + tool name of a completed MCP call.
#[derive(Deserialize)]
struct RawInvocation {
    server: Option<String>,
    tool: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_session() -> Session {
        Session {
            id: "s".into(),
            agent: "codex".into(),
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

    /// Feed raw JSONL lines through the same state machine `parse` uses.
    fn run(lines: &[&str]) -> Session {
        let mut session = empty_session();
        let mut state = ParseState::default();
        for line in lines {
            match serde_json::from_str::<RawLine>(line) {
                Ok(raw) => state.apply(raw, &mut session),
                Err(_) => session.skipped_lines += 1,
            }
        }
        state.finish(&mut session);
        session
    }

    fn usage_total(session: &Session) -> u64 {
        session
            .events
            .iter()
            .filter_map(|e| e.usage)
            .map(|u| u.known_total())
            .sum()
    }

    fn tc(last: u64, cum: u64) -> String {
        format!(
            r#"{{"timestamp":"2026-11-01T10:00:00Z","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{cum},"cached_input_tokens":0,"cache_write_input_tokens":0,"output_tokens":0,"reasoning_output_tokens":0,"total_tokens":{cum}}},"last_token_usage":{{"input_tokens":{last},"cached_input_tokens":0,"cache_write_input_tokens":0,"output_tokens":0,"reasoning_output_tokens":0,"total_tokens":{last}}}}}}}}}"#
        )
    }

    fn record(id: &str, n: u64) -> String {
        format!(
            r#"{{"timestamp":"2026-11-01T10:00:00Z","type":"token_usage_record","payload":{{"response_id":"{id}","usage":{{"input_tokens":{n},"cached_input_tokens":0,"cache_write_input_tokens":0,"output_tokens":0,"reasoning_output_tokens":0,"total_tokens":{n}}}}}}}"#
        )
    }

    /// The reconciliation core: a per-request delta maps DISJOINTLY so its
    /// `known_total()` equals `total_tokens` (no double counting of the cached /
    /// reasoning subsets).
    #[test]
    fn usage_maps_disjointly_to_total_tokens() {
        let last = RawTokenUsage {
            input_tokens: Some(2000),
            cached_input_tokens: Some(500),
            cache_write_input_tokens: Some(250),
            output_tokens: Some(300),
            reasoning_output_tokens: Some(100),
            total_tokens: Some(2300),
        };
        let u = map_usage(&last);
        assert_eq!(u.cache_read, Some(500));
        assert_eq!(u.cache_creation, Some(250));
        assert_eq!(u.input, Some(1250), "input minus cached + written subsets");
        assert_eq!(u.thinking, Some(100));
        assert_eq!(u.output, Some(200), "output minus reasoning subset");
        assert_eq!(
            u.known_total(),
            2300,
            "Σ disjoint fields == total_tokens for the request"
        );
    }

    /// Schema-violating underflow (cached > input) must saturate, never panic.
    #[test]
    fn underflow_saturates_instead_of_panicking() {
        let last = RawTokenUsage {
            input_tokens: Some(100),
            cached_input_tokens: Some(250),
            cache_write_input_tokens: Some(40),
            output_tokens: Some(40),
            reasoning_output_tokens: Some(90),
            total_tokens: Some(140),
        };
        let u = map_usage(&last);
        assert_eq!(u.input, Some(0));
        assert_eq!(u.output, Some(0));
        assert_eq!(u.cache_read, Some(250));
        assert_eq!(u.thinking, Some(90));
    }

    /// `CODEX_HOME` may be a comma-separated list of roots; each contributes its
    /// `sessions` + `archived_sessions` dirs. Empties and whitespace are dropped.
    #[test]
    fn codex_home_parses_comma_separated_roots() {
        std::env::set_var("CODEX_HOME", " /a/one , /b/two ,, /c/three ");
        let roots = codex_roots();
        std::env::remove_var("CODEX_HOME");
        assert_eq!(
            roots,
            vec![
                PathBuf::from("/a/one"),
                PathBuf::from("/b/two"),
                PathBuf::from("/c/three"),
            ],
            "trimmed, empties dropped"
        );
    }

    #[test]
    fn rollout_names_cover_plain_and_compressed() {
        let plain = Path::new("s/2026/11/01/rollout-2026-11-01T10-00-00-abc.jsonl");
        let zst = Path::new("s/2026/11/01/rollout-2026-11-01T10-00-00-abc.jsonl.zst");
        assert_eq!(rollout_stem(plain), Some("rollout-2026-11-01T10-00-00-abc"));
        assert_eq!(rollout_stem(zst), rollout_stem(plain));
        assert!(is_compressed(zst) && !is_compressed(plain));
        assert_eq!(rollout_stem(Path::new("s/notes.txt")), None);
    }

    /// A token_count becomes one Assistant event tagged with the current model,
    /// and a context_compacted becomes a Compaction (older builds).
    #[test]
    fn token_count_and_compaction_map_to_events() {
        let session = run(&[
            r#"{"timestamp":"2026-06-15T10:00:00Z","type":"turn_context","payload":{"model":"gpt-5.5"}}"#,
            r#"{"timestamp":"2026-06-15T10:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":0,"output_tokens":200,"reasoning_output_tokens":50,"total_tokens":1200},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":0,"output_tokens":200,"reasoning_output_tokens":50,"total_tokens":1200}}}}"#,
            r#"{"timestamp":"2026-06-15T10:00:01Z","type":"event_msg","payload":{"type":"context_compacted"}}"#,
        ]);
        assert_eq!(session.events.len(), 2);
        assert_eq!(session.events[0].kind, EventKind::Assistant);
        assert_eq!(session.events[0].model.as_deref(), Some("gpt-5.5"));
        assert!(session.events[0].has_thinking, "reasoning_output_tokens>0");
        assert_eq!(session.events[0].usage.unwrap().known_total(), 1200);
        assert_eq!(session.events[1].kind, EventKind::Compaction);
        assert_eq!(session.model.as_deref(), Some("gpt-5.5"));
    }

    /// Rule 2: a token_count whose cumulative did not move is a re-announcement of
    /// the previous request, not new spend.
    #[test]
    fn reemitted_token_count_is_counted_once() {
        let session = run(&[&tc(100, 100), &tc(100, 100), &tc(50, 150), &tc(50, 150)]);
        assert_eq!(usage_total(&session), 150, "== final cumulative");
        assert_eq!(session.events.len(), 2);
    }

    /// Rules 1+2: a usage record and its token_count mirror are one request; a
    /// record with no mirror (a compaction request) still counts; a repeated
    /// response_id counts once.
    #[test]
    fn usage_records_and_mirrors_count_once_and_compactions_count() {
        let session = run(&[
            &record("resp_1", 100),
            &tc(100, 100),
            &record("resp_compact", 500), // compaction request: no token_count
            r#"{"timestamp":"2026-11-01T10:00:01Z","type":"compacted","payload":{"message":""}}"#,
            &record("resp_2", 70),
            &tc(70, 170),
            &record("resp_2", 70), // the same response recorded again
        ]);
        assert_eq!(usage_total(&session), 100 + 500 + 70);
        let ids: Vec<_> = session
            .events
            .iter()
            .filter_map(|e| e.request_id.clone())
            .collect();
        assert_eq!(ids, ["resp_1", "resp_compact", "resp_2"]);
        assert_eq!(
            session
                .events
                .iter()
                .filter(|e| e.kind == EventKind::Compaction)
                .count(),
            1
        );
    }

    /// Rule 3: a forked sub-agent's replayed parent history is skipped up to the
    /// first inter-agent message; its own work is counted and attributed to the
    /// root session, and the replayed cumulative is not mistaken for new spend.
    #[test]
    fn forked_subagent_skips_replayed_parent_history() {
        let session = run(&[
            r#"{"timestamp":"2026-11-01T10:00:00Z","type":"session_meta","payload":{"id":"child","session_id":"root","parent_thread_id":"parent","forked_from_id":"parent","cwd":"/w"}}"#,
            // The parent's own session_meta, replayed: must not rename the child.
            r#"{"timestamp":"2026-11-01T10:00:00Z","type":"session_meta","payload":{"id":"parent","session_id":"root","cwd":"/w"}}"#,
            r#"{"timestamp":"2026-11-01T10:00:00Z","type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{}","call_id":"inherited"}}"#,
            &tc(900, 900),
            r#"{"timestamp":"2026-11-01T10:00:00Z","type":"compacted","payload":{"message":""}}"#,
            r#"{"timestamp":"2026-11-01T10:00:01Z","type":"inter_agent_communication_metadata","payload":{}}"#,
            &tc(900, 900), // re-announces the inherited cumulative: no new spend
            &tc(40, 940),
        ]);
        assert_eq!(session.id, "child");
        assert_eq!(session.parent_session.as_deref(), Some("root"));
        assert_eq!(
            usage_total(&session),
            40,
            "only the sub-agent's own request"
        );
        assert!(
            session.events.iter().all(|e| e.tool_calls.is_empty()),
            "replayed tool calls are the parent's"
        );
        assert!(session
            .events
            .iter()
            .all(|e| e.kind != EventKind::Compaction));
    }

    /// Current builds report a compaction as a `compacted` line; an older-style
    /// `context_compacted` marker in the same session must not double count it.
    #[test]
    fn compaction_is_not_double_counted_across_formats() {
        let session = run(&[
            r#"{"timestamp":"2026-11-01T10:00:00Z","type":"event_msg","payload":{"type":"context_compacted"}}"#,
            r#"{"timestamp":"2026-11-01T10:00:00Z","type":"compacted","payload":{"message":""}}"#,
        ]);
        let compactions = session
            .events
            .iter()
            .filter(|e| e.kind == EventKind::Compaction)
            .count();
        assert_eq!(compactions, 1);
    }

    #[test]
    fn tool_calls_rejoin_mcp_namespaces_and_cover_custom_tools() {
        let session = run(&[
            r#"{"timestamp":"2026-11-01T10:00:00Z","type":"response_item","payload":{"type":"function_call","namespace":"mcp__acme-db","name":"query","arguments":"{\"sql\":\"x\"}","call_id":"c1"}}"#,
            r#"{"timestamp":"2026-11-01T10:00:01Z","type":"response_item","payload":{"type":"custom_tool_call","name":"exec","input":"ls","call_id":"c2"}}"#,
            r#"{"timestamp":"2026-11-01T10:00:02Z","type":"response_item","payload":{"type":"function_call","namespace":"collaboration","name":"spawn_agent","arguments":"{}","call_id":"c3"}}"#,
        ]);
        let calls: Vec<_> = session.events.iter().flat_map(|e| &e.tool_calls).collect();
        assert_eq!(calls[0].name, "mcp__acme-db__query");
        assert_eq!(calls[0].server.as_deref(), Some("acme-db"));
        assert_eq!(calls[1].name, "exec");
        assert_eq!(calls[1].input_bytes, 2);
        assert_eq!(calls[2].name, "spawn_agent");
        assert_eq!(calls[2].server, None);
    }

    /// `mcp_tool_call_end` synthesizes a server-attributed ToolCall.
    #[test]
    fn mcp_tool_call_end_attributes_server() {
        let raw: RawLine = serde_json::from_str(
            r#"{"timestamp":"2026-06-15T10:00:00Z","type":"event_msg","payload":{"type":"mcp_tool_call_end","invocation":{"server":"acme-db","tool":"query"},"call_id":"c1"}}"#,
        )
        .unwrap();
        let call = mcp_tool_call(&raw.payload).expect("a tool call");
        assert_eq!(call.name, "mcp__acme-db__query");
        assert_eq!(call.server.as_deref(), Some("acme-db"));
    }

    /// Known bookkeeping lines are not "skipped"; a genuinely unknown type is.
    #[test]
    fn bookkeeping_lines_are_not_counted_as_skipped() {
        let session = run(&[
            r#"{"timestamp":"2026-11-01T10:00:00Z","type":"world_state","payload":{}}"#,
            r#"{"timestamp":"2026-11-01T10:00:00Z","type":"retained_context","payload":{}}"#,
            r#"{"timestamp":"2026-11-01T10:00:00Z","type":"inter_agent_communication_metadata","payload":{}}"#,
            r#"{"timestamp":"2026-11-01T10:00:00Z","type":"mystery","payload":{}}"#,
        ]);
        assert_eq!(session.skipped_lines, 1);
    }

    /// Multi-frame zstd streams decode completely; a skippable frame is skipped.
    #[test]
    fn zstd_reader_reads_every_frame() {
        // Two raw-block frames ("ab\n", "cd\n") around a skippable frame.
        fn raw_frame(payload: &[u8]) -> Vec<u8> {
            let mut f = vec![0x28, 0xB5, 0x2F, 0xFD]; // magic
            f.push(0x20); // descriptor: single segment, 1-byte content size
            f.push(payload.len() as u8); // frame content size
            let header = ((payload.len() as u32) << 3) | 1; // last block, raw
            f.extend_from_slice(&header.to_le_bytes()[..3]);
            f.extend_from_slice(payload);
            f
        }
        let mut bytes = raw_frame(b"ab\n");
        bytes.extend_from_slice(&[0x50, 0x2A, 0x4D, 0x18, 2, 0, 0, 0, 0xAA, 0xBB]);
        bytes.extend(raw_frame(b"cd\n"));
        let mut out = String::new();
        ZstdReader::new(&bytes[..])
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        assert_eq!(out, "ab\ncd\n");
    }
}
