# Changelog

All notable changes to skiagram are documented here. Versions follow Semantic Versioning. See
[`release.md`](release.md) for the permanent detailed history, tag commits, artifacts, and
distribution record for every public version.

## [0.2.0] - 2026-12-09

### Added

- Embedded standard pricing (snapshot 2026-12-09) for Claude Fable and Mythos 5.2 and 5.1, Opus 5.5,
  Sonnet 5.5, and Haiku 5.5 (including its above-100K prompt tier); GPT-6.2 Astra/Sol, GPT-6.1
  Sol/Terra, GPT-6 Astra/Sol/Luna/Cyber, and the GPT-5.2/5.1/5, GPT-4.1/4o, and o3 families; and
  Gemini 4 Carbon/Neon/Hydrogen/Argon and Gemini 3.8 Flash.
- Date-aware pricing: official promotional and introductory prices apply only inside their date
  window, by each request's UTC date (Gemini 3.8/3.6 Flash through 2026-12-31, Gemini 4 Carbon
  through 2026-11-30).
- Claude billing modes: Claude Code's `speed: "fast"` and `inference_geo: "us"` are priced from
  Anthropic's fast-mode table and 1.1× multiplier, and reported as `model[fast]` / `model[us]` rows.
- Codex: compressed `rollout-*.jsonl.zst` rollouts are read with a pure-Rust zstd decoder (current
  Codex compresses finished sessions, so earlier versions saw almost none of them).
- Codex: the `token_usage_record` ledger, including compaction requests that `token_count` events
  never report; sub-agent rollouts fold into their root session; MCP tools split into
  `namespace` + `name` and freeform `custom_tool_call` tools are attributed.
- Copilot CLI: per-model session usage from `session.shutdown`, and the model chosen by `auto` mode.
- Exact thinking tokens from Claude Code's `output_tokens_details.thinking_tokens`, and a
  **Thinking** column (summary, JSON `thinking`, TUI turns) for every agent that reports a count.

### Fixed

- Codex: `token_count` events that re-announce the previous request are no longer counted again
  (up to a 1.9× overcount in affected sessions), and the parent history a forked sub-agent replays
  is no longer counted twice.
- Reasoning/thinking tokens that agents report separately (Codex, Gemini) are now included in token
  totals; they were previously billed but left out of the displayed totals.
- Current Claude Code, Codex, and Copilot bookkeeping lines are recognized instead of being counted
  as skipped lines.

### Changed

- Claude Sonnet 5 keeps its $2/$10 price: Anthropic made the launch price standard and cancelled the
  2026-09-01 increase noted in 0.1.2.
- Gemini 3.6 Flash is priced at its promotional rate from 2026-08-13 through 2026-12-31.
- Codex sessions are identified by their thread id instead of the rollout file name.
- Minimum supported Rust version is 1.87.
- Library API (`skiagram-core`): `pricing::lookup` and `PricingTable::lookup` return an owned
  `ModelPricing`; new date-aware `lookup_on` / `lookup_at` / `cost_usd_at`; `Rollup` and
  `DedupStats` gained thinking fields.

## [0.1.2] - 2026-07-31

### Added

- Embedded standard direct-API pricing for Claude Fable/Opus/Sonnet/Mythos 5; GPT-5.6
  Sol/Terra/Luna, GPT-5.5/5.4 families, and GPT-5.3 Codex; and Gemini 3.6 Flash,
  3.5 Flash/Flash-Lite, and 3.1 Pro Preview.
- Provider-published long-context pricing above 272K known prompt tokens for eligible GPT models
  and above 200K for Gemini 3.1 Pro Preview.
- Codex parsing for `cache_write_input_tokens`, kept disjoint from uncached and cached-read input.
- A detailed [pricing reference](docs/pricing.md) with source links and snapshot limitations.

### Changed

- Cache prices are optional per provider and billing dimension. Nonzero usage without a published,
  representable rate is now reported as unpriced instead of using a generic multiplier.
- LiteLLM refresh imports explicit cache prices and long-context tiers only; it no longer derives
  Anthropic-style cache multipliers for other providers.
- WinGet release documentation now records the required explicit-tag workflow dispatch and
  Microsoft review delay.

### Notes

- Claude Sonnet 5 uses its introductory price through 2026-08-31. Its scheduled 2026-09-01 price
  change requires a refreshed snapshot.
- Package-manager binaries remain fully offline and use the embedded snapshot. Online refresh is
  available only in a custom build compiled with the `network` feature.

## [0.1.1] - 2026-06-22

- First maintenance release across the package-manager channels.

## [0.1.0] - 2026-06-20

- First public release.

[0.2.0]: https://github.com/TanvirAnjumApurbo/skiagram/compare/v0.1.2...v0.2.0
[0.1.2]: https://github.com/TanvirAnjumApurbo/skiagram/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/TanvirAnjumApurbo/skiagram/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/TanvirAnjumApurbo/skiagram/releases/tag/v0.1.0
