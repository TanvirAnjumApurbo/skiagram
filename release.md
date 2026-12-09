# skiagram release history

This is the permanent, human-readable history of every public skiagram release. Entries are kept
newest first and are not removed when a newer version ships. The concise change log remains in
[`CHANGELOG.md`](CHANGELOG.md), while GitHub release pages preserve binaries, installers, and
checksums.

## Version index

| Version | Published (UTC) | Tag commit | Release | Compare |
| --- | --- | --- | --- | --- |
| `v0.2.0` | 2026-12-09 16:22 | [`f132deb`](https://github.com/TanvirAnjumApurbo/skiagram/commit/f132deba78bdfb5cad0dd9d9b881b96b085c014c) | [Artifacts and notes](https://github.com/TanvirAnjumApurbo/skiagram/releases/tag/v0.2.0) | [`v0.1.2...v0.2.0`](https://github.com/TanvirAnjumApurbo/skiagram/compare/v0.1.2...v0.2.0) |
| `v0.1.2` | 2026-07-31 18:16 | [`44f4e0b`](https://github.com/TanvirAnjumApurbo/skiagram/commit/44f4e0b340fed12b4b7e52c401a144b535bc98bb) | [Artifacts and notes](https://github.com/TanvirAnjumApurbo/skiagram/releases/tag/v0.1.2) | [`v0.1.1...v0.1.2`](https://github.com/TanvirAnjumApurbo/skiagram/compare/v0.1.1...v0.1.2) |
| `v0.1.1` | 2026-06-22 05:33 | [`bb3bd8b`](https://github.com/TanvirAnjumApurbo/skiagram/commit/bb3bd8ba49850cf5a2d0d68439188179c183f9b5) | [Artifacts and notes](https://github.com/TanvirAnjumApurbo/skiagram/releases/tag/v0.1.1) | [`v0.1.0...v0.1.1`](https://github.com/TanvirAnjumApurbo/skiagram/compare/v0.1.0...v0.1.1) |
| `v0.1.0` | 2026-06-19 19:40 | [`eeb6414`](https://github.com/TanvirAnjumApurbo/skiagram/commit/eeb6414da76fa782d7c83e742d3d1e4d1f9ec055) | [Artifacts and notes](https://github.com/TanvirAnjumApurbo/skiagram/releases/tag/v0.1.0) | Initial public release |

## v0.2.0 — model pricing and agent format refresh

Released with a pricing snapshot dated 2026-12-09, after re-verifying every adapter against real
local logs (Claude Code v2.1.330, Codex 0.14x/0.150, Copilot CLI 1.0.92).

### Added

- Standard direct-API pricing for Claude Fable and Mythos 5.2 and 5.1, Opus 5.5, Sonnet 5.5, and
  Haiku 5.5 with its above-100K prompt tier; GPT-6.2 Astra/Sol, GPT-6.1 Sol/Terra, GPT-6
  Astra/Sol/Luna/Cyber, and the GPT-5.2/5.1/5, GPT-4.1/4o, and o3 families; Gemini 4
  Carbon/Neon/Hydrogen/Argon and Gemini 3.8 Flash.
- Date-aware pricing: official promotional and introductory prices apply by each request's UTC
  date (Gemini 3.8/3.6 Flash through 2026-12-31, Gemini 4 Carbon through 2026-11-30).
- Claude billing modes: fast mode and US-only inference are priced from Anthropic's published
  table and multiplier and reported as `model[fast]` / `model[us]` rows.
- Codex: compressed `rollout-*.jsonl.zst` rollouts, the `token_usage_record` ledger (including
  compaction requests), sub-agent folding into the root session, and MCP / freeform tool attribution.
- Copilot CLI: per-model session usage from `session.shutdown` and the model chosen by `auto` mode.
- Exact thinking tokens from Claude Code and a Thinking column across the summary, JSON, and TUI.

### Fixed

- Codex: re-announced `token_count` events and the parent history replayed by forked sub-agents are
  no longer counted twice.
- Separately reported reasoning/thinking tokens (Codex, Gemini) now count toward token totals.
- Current Claude Code, Codex, and Copilot bookkeeping lines are no longer reported as skipped.

### Changed

- Claude Sonnet 5 keeps $2/$10: Anthropic made the launch price standard and cancelled the
  2026-09-01 increase noted for v0.1.2.
- Codex sessions are identified by thread id. The minimum supported Rust version is 1.87.
- `skiagram-core` API: owned `ModelPricing` lookups, date-aware lookups, and thinking fields on
  `Rollup` and `DedupStats`.

### Important pricing notes

- The Gemini Flash promotion ends 2026-12-31 and the standard rate starts 2027-01-01; both are
  embedded and applied by date, so no snapshot refresh is needed at the boundary.
- Gemini 3.6 Flash's promotional start (2026-08-13) is dated from archived copies of Google's
  pricing page; Google's changelog does not record it. See [`docs/pricing.md`](docs/pricing.md).

### Release process notes

- The first tag push, at
  [`bb28d55`](https://github.com/TanvirAnjumApurbo/skiagram/commit/bb28d5535e0228e599079536917be98350bbe2e9),
  was cancelled before anything was published: GitHub had retired the `macos-14` runner image that
  cargo-dist 0.32 selects for `aarch64-apple-darwin`.
  [`f132deb`](https://github.com/TanvirAnjumApurbo/skiagram/commit/f132deba78bdfb5cad0dd9d9b881b96b085c014c)
  pinned `macos-15`, and the unpublished `v0.2.0` tag was moved to it.
- macOS arm64 runner capacity was constrained on release day; the Apple Silicon build succeeded on
  a re-run of the failed job.
- The WinGet workflow first failed while syncing the `winget-pkgs` fork, because `WINGET_TOKEN` lacks
  the `workflow` scope that upstream's new workflow files require. The fork was synced with
  maintainer credentials, and the second dispatch succeeded.

### Distribution record

- GitHub published five platform archives, their checksums, source archive, shell and PowerShell
  installers, npm package tarball, Homebrew formula, and unified checksum file.
- `skiagram` and `skiagram-core` `0.2.0` were published to crates.io, and the Homebrew tap formula
  was updated to `0.2.0`.
- Scoop `0.2.0` was published in
  [`scoop-bucket`](https://github.com/TanvirAnjumApurbo/scoop-bucket/commit/a65ece53469802b7519174a58aad9167bffda4bb).
- WinGet `0.2.0` was submitted in
  [`microsoft/winget-pkgs#501684`](https://github.com/microsoft/winget-pkgs/pull/501684). Microsoft
  review was still pending when this entry was recorded.
- npm was **not** published: the publish job failed with `E404` on `PUT`, consistent with the
  `NPM_TOKEN` secret (set 2026-06-18) having expired. `npm` still serves `0.1.2` until the secret is
  replaced and the failed job is re-run.

## v0.1.2 — provider-aware pricing refresh

Released with a pricing snapshot dated 2026-07-31.

### Added

- Standard direct-API pricing for GPT-5.6 Sol, Terra, and Luna; GPT-5.5 and GPT-5.4 families;
  GPT-5.3 Codex; Claude Fable, Opus, Sonnet, and Mythos 5; Gemini 3.6 Flash, Gemini 3.5 Flash and
  Flash-Lite; and Gemini 3.1 Pro Preview.
- Published long-context tiers above 272K known prompt tokens for eligible GPT models and above
  200K for Gemini 3.1 Pro Preview.
- Codex support for `cache_write_input_tokens`, accounted for separately from uncached input and
  cached-read input.
- A detailed [`docs/pricing.md`](docs/pricing.md) reference containing exact model keys, rates,
  source links, thresholds, and snapshot limitations.

### Changed

- Cache-read and cache-write prices became optional per model and provider. Nonzero usage without
  a published, representable rate is reported as unpriced instead of being assigned a guessed
  multiplier.
- LiteLLM refresh imports only explicit cache and long-context prices.
- Model matching gained provider-prefix normalization and strict dated-suffix handling.
- Flamegraph and summary cost calculations now use the same effective pricing tier and missing-rate
  behavior.
- README, pricing documentation, changelog, release notes, and Windows package-manager guidance
  were refreshed for this release.

### Important pricing notes

- Claude Sonnet 5 uses its introductory price through 2026-08-31. Its scheduled 2026-09-01 price
  change requires a new snapshot.
- Package-manager binaries remain offline and use the embedded snapshot. Online refresh is
  available only in a custom build compiled with the `network` feature.
- Models whose billable modality cannot be reconstructed safely from agent logs remain unpriced;
  skiagram does not silently substitute a text-only rate.

### Distribution record

- GitHub published five platform archives, their checksums, source archive, shell and PowerShell
  installers, npm package, Homebrew formula, unified checksum file, and distribution manifest.
- `skiagram` and `skiagram-core` `0.1.2` were published to crates.io; `skiagram` `0.1.2` was
  published to npm and the Homebrew tap.
- Scoop `0.1.2` was published in
  [`scoop-bucket`](https://github.com/TanvirAnjumApurbo/scoop-bucket/commit/4a163bfdc55169e85e450225435582005e4f2f33).
- WinGet `0.1.2` was submitted in
  [`microsoft/winget-pkgs#410600`](https://github.com/microsoft/winget-pkgs/pull/410600). Microsoft
  review was still pending when this entry was recorded.

After publication, [`614b911`](https://github.com/TanvirAnjumApurbo/skiagram/commit/614b911cf9217932c5bc3e493a7b3a4e729aa222)
clarified the explicit-tag WinGet dispatch wording; it did not change release binaries.

## v0.1.1 — Windows npm installation fix

The first maintenance release across the package-manager channels.

### Fixed

- Made npm's Windows ZIP extraction work under a Restricted PowerShell execution policy.
- Corrected README shell and PowerShell installer asset URLs.

### Release infrastructure

- Added an explicit manual-dispatch path for WinGet publication.
- Refined npm and cargo-dist release jobs and bumped both Rust crates to `0.1.1`.
- The WinGet update was accepted through
  [`microsoft/winget-pkgs#401179`](https://github.com/microsoft/winget-pkgs/pull/401179).

## v0.1.0 — first public release

The initial public release established skiagram as a local-first Rust CLI and TUI for profiling AI
coding-agent token usage.

### Included

- Correct, deduplicated token and estimated-cost accounting.
- Adapters for Claude Code, Codex CLI, Gemini CLI, and Copilot CLI.
- Context-window bloat attribution, sub-agent attribution, anomaly detection, and task
  classification.
- Interactive TUI, live-tail watch mode, and flamegraph SVG export.
- Configuration support, optional online pricing refresh, and an offline default build.
- A two-crate workspace: `skiagram-core` for domain logic and `skiagram` for CLI/TUI I/O.

### Distribution foundation

- Established cargo-dist release artifacts for Apple Silicon macOS, Intel macOS, ARM64 Linux, x64
  Linux, and x64 Windows.
- Published platform checksums plus shell and PowerShell installers.
- Wired the initial crates.io and WinGet publication jobs.

## Maintaining this history

For every future public version:

1. Add a new entry at the top of the version index and above the previous detailed release.
2. Record the exact tag, tag commit, UTC publication time, comparison link, and GitHub release link.
3. Preserve previous entries. If a historical correction is necessary, describe the correction and
   link the correcting commit instead of silently rewriting the record.
4. Record meaningful user-facing changes, compatibility or pricing deadlines, and package-channel
   publication details.
5. Keep generated binaries and checksums on the corresponding GitHub release page rather than
   duplicating volatile asset metadata here.

