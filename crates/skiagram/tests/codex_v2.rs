//! End-to-end CLI tests for the CURRENT Codex rollout format against
//! `fixtures/codex-v2`: a zstd-compressed parent rollout (`.jsonl.zst`) with the
//! `token_usage_record` ledger, and a forked sub-agent rollout that replays the
//! parent's history before its own work.
//!
//! Hand-derived numbers. Parent (gpt-6.1-sol: $2 in / $10 out / $0.10 cached /
//! $2.50 30-minute write), each delta mapped disjointly:
//!   resp_1       input 5,000  read 4,000 write 1,000 output 300 think 200 = 10,500
//!                cost 10,000 + 3,000 + 2,000 + 400 + 2,500 µ$ = $0.0179
//!   resp_2       input 3,000  read 9,000             output 500 think 300 = 12,800
//!                cost 6,000 + 5,000 + 3,000 + 900 µ$          = $0.0149
//!   resp_compact input 20,000                        output 1,000         = 21,000
//!                cost 40,000 + 10,000 µ$                      = $0.05
//!   resp_3       input 2,000  read 1,000             output 200           =  3,200
//!                cost 4,000 + 2,000 + 100 µ$                  = $0.0061
//! (the token_count mirrors and the re-emitted token_count add nothing).
//! Child (gpt-6-luna: $0.10 / $0.50 / $0.01 / $0.125), own work only:
//!   resp_c1      input 1,500  read 6,000 write 500   output 300 think 100 =  8,400
//!                cost 150 + 150 + 50 + 60 + 62.5 µ$           = $0.0004725

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/codex-v2")
}

fn skiagram() -> Command {
    let mut cmd = Command::cargo_bin("skiagram").expect("binary builds");
    cmd.env("CODEX_HOME", fixtures_dir());
    // Never let an ambient refreshed-price cache perturb the embedded rates.
    cmd.env(
        "SKIAGRAM_PRICING_CACHE",
        fixtures_dir().join("__no_cache__.json"),
    );
    cmd
}

fn summary_json() -> serde_json::Value {
    let output = skiagram()
        .args(["summary", "--json", "--agent", "codex"])
        .output()
        .expect("runs");
    assert!(
        output.status.success(),
        "summary failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("valid JSON")
}

#[test]
fn compressed_and_forked_rollouts_count_every_request_once() {
    let v = summary_json();

    // Both rollouts discovered — the compressed one included — nothing skipped.
    assert_eq!(v["sessions_parsed"], 2);
    assert_eq!(v["skipped_lines"], 0);

    assert_eq!(v["totals"]["requests"], 5);
    assert_eq!(v["totals"]["input"], 31_500);
    assert_eq!(v["totals"]["output"], 2_300);
    assert_eq!(v["totals"]["thinking"], 600);
    assert_eq!(v["totals"]["cache_read"], 20_000);
    assert_eq!(v["totals"]["cache_creation"], 1_500);
    assert_eq!(v["totals"]["incomplete_requests"], 0);
    assert_eq!(v["totals"]["unpriced_requests"], 0);
    let cost = v["totals"]["cost_usd"].as_f64().expect("float");
    assert!((cost - 0.089_372_5).abs() < 1e-12, "got {cost}");

    // Each request reported once: no requestId merging was needed, and the
    // naive sum equals the deduplicated total.
    assert_eq!(v["dedup"]["duplicate_lines_collapsed"], 0);
    assert_eq!(v["dedup"]["naive_known_tokens"], 55_900);
    assert_eq!(v["dedup"]["requests_with_reported_thinking"], 3);

    // One real compaction; the one replayed in the sub-agent is the parent's.
    assert_eq!(v["compactions"], 1);

    // MCP attribution survives the namespace split; the replayed `shell` call
    // belongs to the parent's history and is not counted again.
    assert_eq!(v["by_tool"]["mcp__acme-db__query"]["server"], "acme-db");
    assert_eq!(v["by_tool"]["exec"]["calls"], 1);
    assert!(v["by_tool"].get("shell").is_none());

    assert_eq!(v["by_model"]["gpt-6.1-sol"]["requests"], 4);
    assert_eq!(v["by_model"]["gpt-6-luna"]["requests"], 1);
}

/// §8.3: the sub-agent's spend folds into its root session's row.
#[test]
fn subagent_rollout_folds_into_the_root_session() {
    let v = summary_json();
    let sessions = v["by_session"].as_array().expect("array");
    assert_eq!(sessions.len(), 1, "child folded, not its own row");
    assert_eq!(sessions[0]["id"], "0a1b2c3d-0000-7000-8000-000000000001");
    assert_eq!(sessions[0]["sub_agents"], 1);
    assert_eq!(sessions[0]["sub_agent_tokens"], 8_400);
    assert_eq!(sessions[0]["model"], "gpt-6.1-sol");

    assert_eq!(v["sidechain_totals"]["requests"], 1);
    let side_cost = v["sidechain_totals"]["cost_usd"].as_f64().expect("float");
    assert!((side_cost - 0.000_472_5).abs() < 1e-12, "got {side_cost}");
}

#[test]
fn table_shows_thinking_column_and_new_models() {
    skiagram()
        .args(["summary", "--agent", "codex"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Thinking"))
        .stdout(predicate::str::contains("gpt-6.1-sol"))
        .stdout(predicate::str::contains("gpt-6-luna"))
        .stdout(predicate::str::contains("thinking: 600 token(s) reported"));
}
