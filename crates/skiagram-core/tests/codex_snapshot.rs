//! Snapshot tests for the Codex CLI adapter against the synthetic fixtures.
//! Any schema-handling regression shows up as a snapshot diff.

use std::path::{Path, PathBuf};

use skiagram_core::adapters::{codex::Codex, Adapter};
use skiagram_core::model::{EventKind, SessionRef};

fn fixture_ref(rel: &str) -> SessionRef {
    fixture_in("codex", rel)
}

fn fixture_in(root: &str, rel: &str) -> SessionRef {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(root)
        .join(rel);
    assert!(path.is_file(), "fixture missing: {}", path.display());
    SessionRef {
        path,
        agent: "codex".into(),
        project: None,
        size_bytes: 0,
        modified: None,
    }
}

fn usage_events(session: &skiagram_core::model::Session) -> Vec<skiagram_core::model::Usage> {
    session.events.iter().filter_map(|e| e.usage).collect()
}

const PARENT_ZST: &str =
    "sessions/2026/11/20/rollout-2026-11-20T10-00-00-0a1b2c3d-0000-7000-8000-000000000001.jsonl.zst";
const CHILD: &str =
    "sessions/2026/11/20/rollout-2026-11-20T10-01-00-0a1b2c3d-0000-7000-8000-000000000002.jsonl";

/// The compressed rollout decodes to exactly what its plain-text source says:
/// parsing either yields the same session.
#[test]
fn compressed_rollout_parses_identically_to_its_source() {
    let compressed = Codex
        .parse(&fixture_in("codex-v2", PARENT_ZST))
        .expect("zst parses");
    let source = Codex
        .parse(&fixture_in("codex-v2", "parent-rollout.source.jsonl"))
        .expect("source parses");
    assert_eq!(compressed, source);
}

/// Current-format ledger: 4 records (incl. a compaction request no token_count
/// reports), each token_count mirror and the re-emitted token_count dropped.
#[test]
fn current_format_parent_counts_each_request_once() {
    let session = Codex
        .parse(&fixture_in("codex-v2", PARENT_ZST))
        .expect("parses");
    assert_eq!(session.id, "0a1b2c3d-0000-7000-8000-000000000001");
    assert_eq!(session.parent_session, None);
    assert_eq!(session.skipped_lines, 0, "every current line type is known");
    assert_eq!(session.model.as_deref(), Some("gpt-6.1-sol"));
    let usage = usage_events(&session);
    assert_eq!(usage.len(), 4, "resp_1, resp_2, resp_compact, resp_3");
    let total: u64 = usage.iter().map(|u| u.known_total()).sum();
    assert_eq!(total, 10_500 + 12_800 + 21_000 + 3_200);
    assert_eq!(
        session
            .events
            .iter()
            .filter(|e| e.kind == EventKind::Compaction)
            .count(),
        1
    );
    let tools: Vec<_> = session
        .events
        .iter()
        .flat_map(|e| e.tool_calls.iter().map(|c| c.name.as_str()))
        .collect();
    assert_eq!(tools, ["mcp__acme-db__query", "exec"]);
}

/// A forked sub-agent is attributed to its root session and counts only its
/// own request — the replayed parent history (meta, tool call, usage,
/// compaction) is skipped.
#[test]
fn forked_subagent_counts_only_its_own_work() {
    let session = Codex.parse(&fixture_in("codex-v2", CHILD)).expect("parses");
    assert_eq!(session.id, "0a1b2c3d-0000-7000-8000-000000000002");
    assert_eq!(
        session.parent_session.as_deref(),
        Some("0a1b2c3d-0000-7000-8000-000000000001")
    );
    assert_eq!(session.skipped_lines, 0);
    assert_eq!(session.model.as_deref(), Some("gpt-6-luna"));
    let usage = usage_events(&session);
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0].known_total(), 8_400);
    assert!(session.events.iter().all(|e| e.tool_calls.is_empty()));
    assert!(session
        .events
        .iter()
        .all(|e| e.kind != EventKind::Compaction));
}

#[test]
fn parses_main_session_fixture() {
    let r = fixture_ref("sessions/2026/06/15/rollout-2026-06-15T10-00-00-1f2e3d4c-5b6a-7980-abcd-ef0123456789.jsonl");
    let session = Codex.parse(&r).expect("fixture parses");

    // Hard guarantees before the snapshot: lenient skipping + model surfaced from
    // turn_context, project from session_meta cwd.
    assert_eq!(session.skipped_lines, 2, "1 corrupt + 1 unknown-type line");
    assert_eq!(session.model.as_deref(), Some("gpt-5.6-sol"));
    assert_eq!(session.project.as_deref(), Some("/home/dev/acme-app"));

    // THE reconciliation invariant (Codex analog of §8.1): summing the per-request
    // deltas reconstructs the FINAL cumulative `total_token_usage.total_tokens`,
    // which this fixture sets to 7000. Each token_count → one Assistant event.
    let per_request: u64 = session
        .events
        .iter()
        .filter(|e| e.kind == EventKind::Assistant)
        .filter_map(|e| e.usage)
        .map(|u| u.known_total())
        .sum();
    assert_eq!(
        per_request, 7000,
        "Σ per-request known_total == final cumulative total_tokens"
    );

    // The three token_count events each become exactly one usage-bearing event.
    let usage_events = session
        .events
        .iter()
        .filter(|e| e.kind == EventKind::Assistant && e.usage.is_some())
        .count();
    assert_eq!(usage_events, 3, "one Assistant event per token_count");

    // context_compacted → Compaction.
    assert_eq!(
        session
            .events
            .iter()
            .filter(|e| e.kind == EventKind::Compaction)
            .count(),
        1
    );

    insta::assert_json_snapshot!("main_session", session);
}

#[test]
fn parses_archived_session_fixture() {
    let r = fixture_ref(
        "archived_sessions/rollout-2026-06-14T09-00-00-2a3b4c5d-6e7f-8091-bcde-f01234567890.jsonl",
    );
    let session = Codex.parse(&r).expect("fixture parses");

    assert_eq!(session.skipped_lines, 0);
    assert_eq!(session.model.as_deref(), Some("gpt-5.5-codex"));
    let per_request: u64 = session
        .events
        .iter()
        .filter(|e| e.kind == EventKind::Assistant)
        .filter_map(|e| e.usage)
        .map(|u| u.known_total())
        .sum();
    assert_eq!(
        per_request, 900,
        "single request reconciles to total_tokens"
    );

    insta::assert_json_snapshot!("archived_session", session);
}
