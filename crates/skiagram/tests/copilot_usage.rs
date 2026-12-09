//! End-to-end CLI tests for current GitHub Copilot CLI logs (1.0.92 shapes)
//! against `fixtures/copilot-usage`: `auto` model routing and the per-model
//! session totals of `session.shutdown`.
//!
//! Hand-derived numbers. `inputTokens` 120,000 includes 90,000 cached reads and
//! 20,000 cache writes; reasoning 500 is inside output 2,000:
//!   input 10,000, cache read 90,000, cache write 20,000, output 1,500,
//!   thinking 500 = 122,000 tokens.
//! gpt-5.6-luna ($0.20 in / $1.20 out / $0.02 cached / $0.25 30-minute write):
//!   2,000 + 1,800 + 600 + 1,800 + 5,000 µ$ = $0.0112.

use std::path::{Path, PathBuf};

use assert_cmd::Command;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/copilot-usage")
}

#[test]
fn shutdown_totals_are_priced_and_auto_resolves_to_the_real_model() {
    let output = Command::cargo_bin("skiagram")
        .expect("binary builds")
        .env("COPILOT_HOME", fixtures_dir())
        .env(
            "SKIAGRAM_PRICING_CACHE",
            fixtures_dir().join("__no_cache__.json"),
        )
        .args(["summary", "--json", "--agent", "copilot"])
        .output()
        .expect("runs");
    assert!(
        output.status.success(),
        "summary failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).expect("valid JSON");

    // Every 1.0.92 event type is recognized; nothing is skipped.
    assert_eq!(v["skipped_lines"], 0);

    // One session × model aggregate (Copilot logs no per-request usage).
    assert_eq!(v["totals"]["requests"], 1);
    assert_eq!(v["totals"]["input"], 10_000);
    assert_eq!(v["totals"]["cache_read"], 90_000);
    assert_eq!(v["totals"]["cache_creation"], 20_000);
    assert_eq!(v["totals"]["output"], 1_500);
    assert_eq!(v["totals"]["thinking"], 500);
    assert_eq!(v["totals"]["unpriced_requests"], 0);
    let cost = v["totals"]["cost_usd"].as_f64().expect("float");
    assert!((cost - 0.0112).abs() < 1e-12, "got {cost}");

    // `auto` never shows up as a model; the routed model does.
    assert!(v["by_model"].get("gpt-5.6-luna").is_some());
    assert!(v["by_model"].get("auto").is_none());
    let sessions = v["by_session"].as_array().expect("array");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["model"], "gpt-5.6-luna");
    assert_eq!(sessions[0]["project"], "acme-cli");

    // Structure is still captured alongside the usage.
    assert_eq!(v["by_tool"]["bash"]["calls"], 1);
}
