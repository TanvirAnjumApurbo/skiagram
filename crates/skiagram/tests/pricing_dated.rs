//! End-to-end check that official dated prices apply by request date, using
//! `fixtures/gemini-dated`: two identical Gemini 3.8 Flash requests, one on
//! 2026-12-31 (Google's promotional rate, "through December 31, 2026") and one
//! on 2027-01-01 (the standard rate "starting January 1, 2027").
//!
//! Each request: 1,000,000 input, 100,000 output, 50,000 thinking (output rate).
//!   2026-12-31: 1,000,000 × $0.75 + 150,000 × $3.75 = $1.3125
//!   2027-01-01: 1,000,000 × $1.50 + 150,000 × $7.50 = $2.625

use std::path::{Path, PathBuf};

use assert_cmd::Command;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/gemini-dated")
}

#[test]
fn promotional_window_prices_by_request_date() {
    let output = Command::cargo_bin("skiagram")
        .expect("binary builds")
        .env("GEMINI_HOME", fixtures_dir())
        .env(
            "SKIAGRAM_PRICING_CACHE",
            fixtures_dir().join("__no_cache__.json"),
        )
        .args(["summary", "--json", "--agent", "gemini"])
        .output()
        .expect("runs");
    assert!(
        output.status.success(),
        "summary failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).expect("valid JSON");

    assert_eq!(v["totals"]["requests"], 2);
    assert_eq!(v["totals"]["thinking"], 100_000);
    assert_eq!(v["totals"]["unpriced_requests"], 0);

    let day = |d: &str| v["by_day"][d]["cost_usd"].as_f64().expect("priced day");
    assert!((day("2026-12-31") - 1.3125).abs() < 1e-9);
    assert!((day("2027-01-01") - 2.625).abs() < 1e-9);
    let total = v["totals"]["cost_usd"].as_f64().expect("float");
    assert!((total - 3.9375).abs() < 1e-9, "got {total}");
}
