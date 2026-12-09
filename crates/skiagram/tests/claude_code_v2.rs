//! End-to-end CLI tests for CURRENT Claude Code transcripts (v2.1.330 shapes)
//! against `fixtures/claude-code-v2`: exact thinking tokens, Anthropic fast mode,
//! US-only inference, Haiku 5.5's prompt tier, and the newer bookkeeping lines.
//!
//! Hand-derived numbers (thinking split out of output, priced at output rate):
//!   req_v2_a  claude-opus-5-5 fast — 2 lines, one request.
//!             input 10, output 300, thinking 900, 1h cache write 40,000
//!             fast rates $8 / $40 / 1h $16:
//!             80 + 12,000 + 36,000 + 640,000 µ$ = $0.68808
//!   req_v2_b  claude-sonnet-5-5 — input 5, output 400, thinking 0,
//!             5m write 2,000, read 40,000 at $2 / $10 / $2.50 / $0.10:
//!             10 + 4,000 + 5,000 + 4,000 µ$ = $0.01301
//!   req_v2_c  claude-haiku-5-5, inference_geo "us" — prompt 60,000 + 50,000
//!             read = 110,000 > 100,000, so the higher row ×1.1:
//!             input 60,000 × $0.55 + (750 + 250) × $2.75 + 50,000 × $0.055
//!             = 33,000 + 2,750 + 2,750 µ$ = $0.0385

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude-code-v2")
}

fn skiagram() -> Command {
    let mut cmd = Command::cargo_bin("skiagram").expect("binary builds");
    cmd.env("CLAUDE_CONFIG_DIR", fixtures_dir());
    cmd.env(
        "SKIAGRAM_PRICING_CACHE",
        fixtures_dir().join("__no_cache__.json"),
    );
    cmd
}

#[test]
fn current_transcript_prices_billing_modes_and_exact_thinking() {
    let output = skiagram()
        .args(["summary", "--json", "--agent", "claude-code"])
        .output()
        .expect("runs");
    assert!(
        output.status.success(),
        "summary failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).expect("valid JSON");

    // Every v2.1.330 bookkeeping line is recognized; nothing is skipped.
    assert_eq!(v["skipped_lines"], 0);

    assert_eq!(v["totals"]["requests"], 3);
    assert_eq!(v["totals"]["input"], 60_015);
    assert_eq!(v["totals"]["output"], 1_450);
    assert_eq!(v["totals"]["thinking"], 1_150);
    assert_eq!(v["totals"]["cache_creation"], 42_000);
    assert_eq!(v["totals"]["cache_read"], 90_000);
    assert_eq!(v["totals"]["incomplete_requests"], 0);
    assert_eq!(v["totals"]["unpriced_requests"], 0);
    let cost = v["totals"]["cost_usd"].as_f64().expect("float");
    assert!((cost - 0.73959).abs() < 1e-9, "got {cost}");

    // Billing modes are their own model rows, priced from the published tables.
    let fast = v["by_model"]["claude-opus-5-5[fast]"]["cost_usd"]
        .as_f64()
        .expect("fast row");
    assert!((fast - 0.68808).abs() < 1e-9, "got {fast}");
    let us = v["by_model"]["claude-haiku-5-5[us]"]["cost_usd"]
        .as_f64()
        .expect("us row");
    assert!((us - 0.0385).abs() < 1e-9, "got {us}");
    assert!(v["by_model"].get("claude-sonnet-5-5").is_some());

    // requestId dedup still collapses the two lines of req_v2_a.
    assert_eq!(v["dedup"]["duplicate_lines_collapsed"], 1);
    assert_eq!(v["dedup"]["naive_known_tokens"], 235_825);
    // Exact thinking counts: the encrypted thinking block of req_v2_a is no
    // longer "unmeasurable", and no char estimate is needed.
    assert_eq!(v["dedup"]["requests_with_thinking"], 2);
    assert_eq!(v["dedup"]["requests_with_reported_thinking"], 2);
    assert_eq!(v["dedup"]["requests_with_encrypted_thinking"], 0);
    assert_eq!(v["dedup"]["thinking_chars_total"], 0);

    assert_eq!(v["by_tool"]["Read"]["calls"], 1);
}

#[test]
fn table_reports_exact_thinking_and_variant_models() {
    skiagram()
        .args(["summary", "--agent", "claude-code"])
        .assert()
        .success()
        .stdout(predicate::str::contains("claude-opus-5-5[fast]"))
        .stdout(predicate::str::contains("claude-haiku-5-5[us]"))
        .stdout(predicate::str::contains(
            "thinking: 1,150 token(s) reported by the agent across 2 request(s)",
        ))
        .stdout(predicate::str::contains("extended thinking without a reported count").not());
}
