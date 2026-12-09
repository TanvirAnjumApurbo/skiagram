# Pricing reference

Skiagram `v0.2.0` embeds the snapshot below, refreshed **2026-12-09**. Prices are
USD per 1 million tokens and represent each provider's standard, direct API rate:
OpenAI API Standard, Anthropic Claude API global standard, and Gemini Developer
API Paid Standard. They are estimates, not invoices.

The snapshot does not model batch, flex, OpenAI fast/priority/ultrafast, cloud
reseller, regional endpoint uplifts, tool/search charges, or separate image/audio
rates. Those choices require request metadata that local agent logs do not
reliably expose. Two Anthropic billing modes that Claude Code does log are modeled
(see [Billing modes](#billing-modes)).

`-` means that skiagram has no published, representable rate for that token
category. A nonzero count in such a category makes that request **unpriced**;
skiagram never substitutes a generic multiplier. Missing token counts are omitted
from the estimate and reported as an incomplete lower bound. Separately reported
thinking tokens use the output-token rate.

## Embedded rates

### Anthropic

| Model ID | Input | Cache read | Cache write (5m) | Cache write (1h) | Output |
|---|---:|---:|---:|---:|---:|
| `claude-fable-5-2` | $8 | $0.20 | $10 | $16 | $40 |
| `claude-mythos-5-2` | $8 | $0.20 | $10 | $16 | $40 |
| `claude-fable-5-1` | $10 | $0.25 | $12.50 | $20 | $50 |
| `claude-mythos-5-1` | $10 | $0.25 | $12.50 | $20 | $50 |
| `claude-fable-5` | $10 | $1 | $12.50 | $20 | $50 |
| `claude-mythos-5` | $10 | $1 | $12.50 | $20 | $50 |
| `claude-opus-5-5` | $4 | $0.20 | $5 | $8 | $20 |
| `claude-opus-5` | $5 | $0.50 | $6.25 | $10 | $25 |
| `claude-sonnet-5-5` | $2 | $0.10 | $2.50 | $4 | $10 |
| `claude-sonnet-5` | $2 | $0.20 | $2.50 | $4 | $10 |
| `claude-haiku-5-5` (prompt ≤ 100K) | $0.10 | $0.01 | $0.125 | $0.20 | $0.50 |
| `claude-haiku-5-5` (prompt > 100K) | $0.50 | $0.05 | $0.625 | $1 | $2.50 |
| `claude-sonnet-4-6` | $3 | $0.30 | $3.75 | $6 | $15 |
| `claude-sonnet-4-5` | $3 | $0.30 | $3.75 | $6 | $15 |
| `claude-sonnet-4` | $3 | $0.30 | $3.75 | $6 | $15 |
| `claude-3-7-sonnet` (retired) | $3 | $0.30 | $3.75 | $6 | $15 |
| `claude-opus-4-8` | $5 | $0.50 | $6.25 | $10 | $25 |
| `claude-opus-4-7` | $5 | $0.50 | $6.25 | $10 | $25 |
| `claude-opus-4-6` | $5 | $0.50 | $6.25 | $10 | $25 |
| `claude-opus-4-5` | $5 | $0.50 | $6.25 | $10 | $25 |
| `claude-opus-4-1` | $15 | $1.50 | $18.75 | $30 | $75 |
| `claude-opus-4` | $15 | $1.50 | $18.75 | $30 | $75 |
| `claude-haiku-4-5` | $1 | $0.10 | $1.25 | $2 | $5 |
| `claude-3-5-haiku` (retired) | $0.80 | $0.08 | $1 | $1.60 | $4 |

Cache reads are published per model: 0.025× input for Fable/Mythos 5.2 and 5.1,
0.05× for Opus 5.5 and Sonnet 5.5, and 0.1× everywhere else. Cache writes are
1.25× (5-minute) and 2× (1-hour) input. Claude Sonnet 5's $2/$10 launch price is
now its standard price; the increase once scheduled for 2026-09-01 was cancelled.

Claude Haiku 5.5 moves the **whole request** to the higher row when its prompt is
over 100,000 tokens, counting input, cache reads, and cache writes. Every other
Claude model listed here prices its full context window at the standard rate.

Retired models keep their last published rates so historical transcripts stay
priced.

#### Billing modes

Claude Code records `usage.speed` and `usage.inference_geo` on every request.
Requests that use a non-standard mode are reported as their own model rows,
`claude-opus-5-5[fast]`, `claude-opus-5-5[us]`, or `claude-opus-5-5[fast,us]`,
and priced as follows:

| Fast mode | Input | Cache read | Cache write (5m) | Cache write (1h) | Output |
|---|---:|---:|---:|---:|---:|
| `claude-fable-5-2[fast]` | $16 | $0.40 | $20 | $32 | $80 |
| `claude-mythos-5-2[fast]` | $16 | $0.40 | $20 | $32 | $80 |
| `claude-opus-5-5[fast]` | $8 | $0.40 | $10 | $16 | $40 |
| `claude-opus-5[fast]` | $10 | $1 | $12.50 | $20 | $50 |

Input and output are Anthropic's published fast-mode rates. Fast mode stacks
with the model's cache multipliers, so the cache columns apply those published
multipliers to the fast input price. Fast mode on any other model is unpriced.

`inference_geo: "us"` (US-only inference, Claude 4.6 and later) multiplies every
rate of the request, including Haiku 5.5's over-100K row, by **1.1**. The two
modes stack. An unknown `[variant]` makes a request unpriced.

### OpenAI

Standard rates for prompts of at most 272,000 input tokens. Above that, the
**whole request** moves to the long-context columns; skiagram counts input, cache
reads, and cache writes toward the threshold.

| Model ID | Input | Cached input | Cache write (30m) | Output | Long input | Long cached | Long write | Long output |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `gpt-6.2-astra` | $8 | $0.40 | $10 | $40 | $16 | $0.80 | $20 | $60 |
| `gpt-6.2-sol` | $2 | $0.10 | $2.50 | $10 | $4 | $0.20 | $5 | $15 |
| `gpt-6.1-sol` | $2 | $0.10 | $2.50 | $10 | $4 | $0.20 | $5 | $15 |
| `gpt-6.1-terra` | $1 | $0.05 | $1.25 | $5 | $2 | $0.10 | $2.50 | $7.50 |
| `gpt-6-astra` | $10 | $1 | $12.50 | $50 | $20 | $2 | $25 | $75 |
| `gpt-6-sol` | $2 | $0.20 | $2.50 | $10 | $4 | $0.40 | $5 | $15 |
| `gpt-6-luna` | $0.10 | $0.01 | $0.125 | $0.50 | $0.20 | $0.02 | $0.25 | $0.75 |
| `gpt-6-cyber` | $20 | $2 | $25 | $100 | $40 | $4 | $50 | $150 |
| `gpt-5.6-sol` | $5 | $0.50 | $6.25 | $30 | $10 | $1 | $12.50 | $45 |
| `gpt-5.6-terra` | $2 | $0.20 | $2.50 | $12 | $4 | $0.40 | $5 | $18 |
| `gpt-5.6-luna` | $0.20 | $0.02 | $0.25 | $1.20 | $0.40 | $0.04 | $0.50 | $1.80 |
| `gpt-5.6` (alias of `gpt-5.6-sol`) | $5 | $0.50 | $6.25 | $30 | $10 | $1 | $12.50 | $45 |
| `gpt-5.5-pro` | $30 | - | - | $180 | $60 | - | - | $270 |
| `gpt-5.5` | $5 | $0.50 | - | $30 | $10 | $1 | - | $45 |
| `gpt-5.4-pro` | $30 | - | - | $180 | $60 | - | - | $270 |
| `gpt-5.4` | $2.50 | $0.25 | - | $15 | $5 | $0.50 | - | $22.50 |

OpenAI also publishes a 12-hour cache-write column (2× the 30-minute rate). Codex
logs report `cache_write_input_tokens` without a retention period, so cache
writes are priced at the 30-minute rate, the same column skiagram `v0.1.2` used.

Flat-rate models (no long-context column published):

| Model ID | Input | Cached input | Output |
|---|---:|---:|---:|
| `gpt-5.4-mini` | $0.75 | $0.075 | $4.50 |
| `gpt-5.4-nano` | $0.20 | $0.02 | $1.25 |
| `gpt-5.3-codex` | $1.75 | $0.175 | $14 |
| `gpt-5.2-pro` | $21 | - | $168 |
| `gpt-5.2` | $1.75 | $0.175 | $14 |
| `gpt-5.1` | $1.25 | $0.125 | $10 |
| `gpt-5-pro` | $15 | - | $120 |
| `gpt-5-mini` | $0.25 | $0.025 | $2 |
| `gpt-5-nano` | $0.05 | $0.005 | $0.40 |
| `gpt-5` | $1.25 | $0.125 | $10 |
| `gpt-4.1-mini` | $0.40 | $0.10 | $1.60 |
| `gpt-4.1` | $2 | $0.50 | $8 |
| `gpt-4o-mini` | $0.15 | $0.075 | $0.60 |
| `gpt-4o` | $2.50 | $1.25 | $10 |
| `o3-pro` | $20 | - | $80 |
| `o3` | $2 | $0.50 | $8 |

Codex product aliases without a published API rate stay unpriced, for example
`codex-auto-review` (Codex's automatic-review model), `gpt-5.2-codex`, and
`gpt-5-codex`. `gpt-5.6-cyber` and `gpt-5.5-cyber-preview` stay unpriced because
no long-context rate is published for them.

### Google

| Model ID | Input | Cached input | Cache write/storage | Output |
|---|---:|---:|---:|---:|
| `gemini-4-carbon` | $4 | $0.20 | - | $20 |
| `gemini-4-neon` | $3 | $0.15 | - | $15 |
| `gemini-4-hydrogen` | $1.50 | $0.075 | - | $7.50 |
| `gemini-4-argon` (deprecated) | $4 | $0.20 | - | $20 |
| `gemini-3.8-flash` | $1.50 | $0.15 | - | $7.50 |
| `gemini-3.6-flash` | $1.50 | $0.15 | - | $7.50 |
| `gemini-3.5-flash-lite` | $0.30 | $0.03 | - | $2.50 |
| `gemini-3.5-flash` (deprecated) | $1.50 | $0.15 | - | $9 |
| `gemini-3.1-pro-preview-customtools` | $2 | $0.20 | - | $12 |
| `gemini-3.1-pro-preview` | $2 | $0.20 | - | $12 |

The Flash rows are the standard rates; see [Dated prices](#dated-prices) for the
promotion that applies through 2026-12-31. For both Gemini 3.1 Pro Preview IDs,
prompts above 200,000 known prompt tokens switch the whole request to $4 input,
$0.40 cached input, and $18 output. Exactly 200,000 remains at the base rate.

Gemini 4 models use implicit caching only. Google bills explicit context-cache
storage by token-hour, which the agent logs cannot reconstruct, so skiagram records
cached reads but deliberately leaves cache creation/storage unpriced.

`gemini-3-flash-preview`, `gemini-3.1-flash-lite`, and `gemini-2.5-flash-lite`
deliberately remain unpriced: Google publishes different input/cache rates by
modality, while the Gemini CLI token totals do not identify which tokens were
audio. `gemini-3.7-flash` (deprecated; routes to 3.8 Flash) and the mutable
`gemini-flash-latest` alias are not pinned to a rate either.

## Dated prices

Some official prices apply only within a date window. Skiagram applies them by
each request's **UTC date**; a request without a timestamp uses the standard
rate. Providers do not state a timezone for these boundaries, so usage within a
few hours of a boundary may be priced at the adjacent rate.

| Model ID | Window | Rate in the window |
|---|---|---|
| `gemini-3.8-flash` | launch (2026-09-02) → 2026-12-31 | $0.75 input, $0.075 cached, $3.75 output |
| `gemini-3.6-flash` | 2026-08-13 → 2026-12-31 | $0.75 input, $0.075 cached, $3.75 output |
| `gemini-4-carbon` | launch (2026-11-10) → 2026-11-30 | $2 input, $10 output; cached input unpriced |
| `gemini-4-argon` | launch → 2026-11-30 | introductory rates not published: unpriced |
| `gemini-3.5-flash` | 2026-10-08 → | routed to Gemini 3.6 Flash, no rate published: unpriced |

Google's pricing page lists the Flash promotion as "through December 31, 2026"
with the standard rate "starting January 1, 2027". Gemini 3.6 Flash launched on
2026-07-21 at the standard rate; its move to the promotional rate on 2026-08-13,
the day Gemini 3.7 Flash launched with an introductory price through 2026-12-31,
is dated from archived copies of the pricing page, since the changelog does not
record it. Gemini 4 Carbon's introductory rate and its end date are in Google's
changelog, which publishes no introductory cache rate. A request that read cached
tokens in that window is therefore unpriced.

## Model matching

Keys are matched exactly after removing known Anthropic, OpenAI, Google, and
Gemini API wrappers such as `anthropic/`, `anthropic.`, `global.anthropic.`,
`openai/`, `google/`, `gemini/`, `models/`, and `publishers/google/models/`.
GitHub Copilot's dotted Claude IDs (`claude-opus-4.6`) map to Anthropic's
hyphenated IDs. Exactly eight-digit dated release suffixes such as `-20250929`
and `@20250929` are accepted. A new minor or generation suffix is not inherited:
for example, `claude-opus-5-1` stays unpriced until an explicit rate exists.

## Embedded snapshot and optional refresh

Package-manager binaries, including WinGet, use the embedded snapshot and contain
no network fetch code. A valid local pricing cache is still read automatically and
overrides matching embedded rows, including dated windows; a missing or malformed
cache falls back safely to the embedded tables.

`--refresh-pricing` is available only in a custom build compiled with
`--features network`. It fetches LiteLLM's public pricing table, writes provenance
and per-model overrides to `$SKIAGRAM_PRICING_CACHE` or the platform config
directory's `skiagram/pricing-cache.json`, and then uses that cache on later
offline runs. Fetch failure is non-fatal. Refresh data can override existing
models or add new ones, but it does not add effective-date handling.

## Official sources

- [OpenAI API pricing](https://developers.openai.com/api/docs/pricing)
- [Anthropic Claude pricing](https://platform.claude.com/docs/en/about-claude/pricing)
- [Google Gemini Developer API pricing](https://ai.google.dev/gemini-api/docs/pricing)
- [Google Gemini API changelog](https://ai.google.dev/gemini-api/docs/changelog) and
  [deprecations](https://ai.google.dev/gemini-api/docs/deprecations)

The optional refresh source is
[LiteLLM's model price table](https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json),
which is an aggregator rather than a provider billing source.
