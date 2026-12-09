//! Model pricing: embedded snapshot, USD per **million** tokens.
//!
//! Sources: the official OpenAI, Anthropic, and Google pricing pages (exact
//! links and per-row notes live in `docs/pricing.md`). The manually curated
//! snapshot was refreshed 2026-12-09. It uses standard direct-API rates; batch,
//! flex, priority/"fast" OpenAI tiers, cloud-reseller and regional uplifts need
//! request metadata the local agent logs do not expose and are therefore not
//! guessed.
//!
//! Resolving the price of ONE request ([`PricingTable::lookup_on`]):
//! 1. normalize the model id (provider prefixes; GitHub Copilot's dotted Claude
//!    versions such as `claude-opus-4.6`);
//! 2. split an optional `[variant,…]` suffix that an adapter attaches when the
//!    agent log reports a non-standard billing mode (see [`with_variants`]);
//! 3. a runtime override (refresh cache) wins; otherwise an official dated
//!    window in [`DATED`] covering the request's UTC date (introductory or
//!    promotional prices); otherwise the [`SNAPSHOT`] row;
//! 4. apply the variant: `fast` swaps in the published [`FAST_MODE`] row and
//!    `us` multiplies every rate by [`US_INFERENCE_MULTIPLIER`].
//!
//! RULES (CLAUDE.md §8):
//! - cache-read and cache-creation are priced separately (§8.4). Cache rates are
//!   optional because providers expose different billable cache dimensions; a
//!   nonzero usage field with no published rate makes the request unpriced.
//! - models NOT in this table are never guessed at; they surface as "unpriced"
//!   (for example private product aliases or a future generation past this
//!   snapshot — a bare numeric suffix like `claude-opus-5-1` must NOT inherit
//!   `claude-opus-5`'s price). An unknown `[variant]` is unpriced too.
//! - every cost figure traces to (model, date window, token type, unit price)
//!   via these tables — no magic numbers anywhere else (§8.7).

use jiff::civil::{date, Date};
use jiff::{tz::TimeZone, Timestamp};

use crate::model::Usage;

/// Alternate rates applied when a request's known prompt tokens exceed a
/// provider-published threshold.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LongContextPricing {
    pub input_threshold: u64,
    pub input: f64,
    pub output: f64,
    pub cache_read: Option<f64>,
    pub cache_write_5m: Option<f64>,
    pub cache_write_1h: Option<f64>,
}

/// USD per 1,000,000 tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelPricing {
    pub input: f64,
    pub output: f64,
    /// Cached-input/read rate, when the provider publishes one.
    pub cache_read: Option<f64>,
    /// Default/unsplit cache-write rate: Anthropic's 5-minute TTL, OpenAI's
    /// 30-minute write.
    pub cache_write_5m: Option<f64>,
    /// Anthropic's separately published 1-hour cache-write rate. `None` for
    /// providers whose logs/rate cards do not expose that TTL dimension.
    pub cache_write_1h: Option<f64>,
    /// Higher rates for long prompts, when the provider publishes a threshold.
    pub long_context: Option<LongContextPricing>,
}

impl ModelPricing {
    /// Every rate (including the long-context tier) multiplied by `factor` —
    /// used for a provider-published uniform multiplier, never for estimation.
    fn scaled(self, factor: f64) -> Self {
        let mul = |rate: Option<f64>| rate.map(|r| r * factor);
        Self {
            input: self.input * factor,
            output: self.output * factor,
            cache_read: mul(self.cache_read),
            cache_write_5m: mul(self.cache_write_5m),
            cache_write_1h: mul(self.cache_write_1h),
            long_context: self.long_context.map(|tier| LongContextPricing {
                input_threshold: tier.input_threshold,
                input: tier.input * factor,
                output: tier.output * factor,
                cache_read: mul(tier.cache_read),
                cache_write_5m: mul(tier.cache_write_5m),
                cache_write_1h: mul(tier.cache_write_1h),
            }),
        }
    }
}

/// An official price that applied only inside a date window (an introductory or
/// promotional rate). Bounds are inclusive UTC dates; `None` means unbounded on
/// that side. Providers do not state a timezone for these boundaries, so usage
/// within a few hours of a boundary may land in the adjacent window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DatedPricing {
    pub key: &'static str,
    /// First date the window's price applies (inclusive); `None` = since launch.
    pub from: Option<Date>,
    /// Last date the window's price applies (inclusive); `None` = open-ended.
    pub until: Option<Date>,
    /// The window's rates. `None` when the provider documented that a different
    /// price applied in the window without publishing every rate needed — such
    /// requests are reported as unpriced, never assigned the standard rate.
    pub pricing: Option<ModelPricing>,
}

impl DatedPricing {
    fn contains(&self, day: Date) -> bool {
        self.from.is_none_or(|from| day >= from) && self.until.is_none_or(|until| day <= until)
    }
}

/// Rates selected for one request after applying any provider-published
/// long-context threshold. Kept crate-private so analyses that break cost into
/// token-type leaves use exactly the same tier selection as [`cost_usd`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EffectivePricing {
    pub input: f64,
    pub output: f64,
    pub cache_read: Option<f64>,
    pub cache_write_5m: Option<f64>,
    pub cache_write_1h: Option<f64>,
}

const fn flat(
    input: f64,
    output: f64,
    cache_read: Option<f64>,
    cache_write_5m: Option<f64>,
    cache_write_1h: Option<f64>,
) -> ModelPricing {
    ModelPricing {
        input,
        output,
        cache_read,
        cache_write_5m,
        cache_write_1h,
        long_context: None,
    }
}

const fn tiered(
    input: f64,
    output: f64,
    cache_read: Option<f64>,
    cache_write_5m: Option<f64>,
    cache_write_1h: Option<f64>,
    long_context: LongContextPricing,
) -> ModelPricing {
    ModelPricing {
        input,
        output,
        cache_read,
        cache_write_5m,
        cache_write_1h,
        long_context: Some(long_context),
    }
}

/// OpenAI's long-context rule: prompts above 272K known input tokens move the
/// whole request to the long-context column. Cache writes are the 30-minute
/// write column (Codex logs report no write TTL; see docs/pricing.md).
const fn openai(
    short: (f64, f64, Option<f64>, Option<f64>),
    long: (f64, f64, Option<f64>, Option<f64>),
) -> ModelPricing {
    tiered(
        short.0,
        short.1,
        short.2,
        short.3,
        None,
        LongContextPricing {
            input_threshold: 272_000,
            input: long.0,
            output: long.1,
            cache_read: long.2,
            cache_write_5m: long.3,
            cache_write_1h: None,
        },
    )
}

/// Embedded standard-rate pricing snapshot (2026-12-09). Keys are model-id
/// prefixes; a dated release suffix (`-20250929` / `@20250929`) is accepted, a
/// minor-version suffix is not (so `claude-opus-4-8` does NOT silently price as
/// `claude-opus-4`). Time-limited official rates live in [`DATED`] and take
/// precedence inside their window.
pub const SNAPSHOT: &[(&str, ModelPricing)] = &[
    // Anthropic Claude API, global standard. Cache writes: 5m = 1.25x and
    // 1h = 2x input. Cache reads: 0.025x for Fable/Mythos 5.1+, 0.05x for
    // Opus/Sonnet 5.5, 0.1x elsewhere (all as published, not derived here).
    (
        "claude-fable-5-2",
        flat(8.0, 40.0, Some(0.2), Some(10.0), Some(16.0)),
    ),
    (
        "claude-mythos-5-2",
        flat(8.0, 40.0, Some(0.2), Some(10.0), Some(16.0)),
    ),
    (
        "claude-fable-5-1",
        flat(10.0, 50.0, Some(0.25), Some(12.5), Some(20.0)),
    ),
    (
        "claude-mythos-5-1",
        flat(10.0, 50.0, Some(0.25), Some(12.5), Some(20.0)),
    ),
    (
        "claude-fable-5",
        flat(10.0, 50.0, Some(1.0), Some(12.5), Some(20.0)),
    ),
    (
        "claude-mythos-5",
        flat(10.0, 50.0, Some(1.0), Some(12.5), Some(20.0)),
    ),
    (
        "claude-opus-5-5",
        flat(4.0, 20.0, Some(0.2), Some(5.0), Some(8.0)),
    ),
    (
        "claude-opus-5",
        flat(5.0, 25.0, Some(0.5), Some(6.25), Some(10.0)),
    ),
    (
        "claude-sonnet-5-5",
        flat(2.0, 10.0, Some(0.1), Some(2.5), Some(4.0)),
    ),
    // Sonnet 5's launch price became its standard price; the scheduled
    // 2026-09-01 increase was cancelled.
    (
        "claude-sonnet-5",
        flat(2.0, 10.0, Some(0.2), Some(2.5), Some(4.0)),
    ),
    // Haiku 5.5: a prompt over 100,000 tokens (input + cache reads + cache
    // writes) moves the whole request to the higher row.
    (
        "claude-haiku-5-5",
        tiered(
            0.1,
            0.5,
            Some(0.01),
            Some(0.125),
            Some(0.2),
            LongContextPricing {
                input_threshold: 100_000,
                input: 0.5,
                output: 2.5,
                cache_read: Some(0.05),
                cache_write_5m: Some(0.625),
                cache_write_1h: Some(1.0),
            },
        ),
    ),
    (
        "claude-sonnet-4-6",
        flat(3.0, 15.0, Some(0.3), Some(3.75), Some(6.0)),
    ),
    (
        "claude-sonnet-4-5",
        flat(3.0, 15.0, Some(0.3), Some(3.75), Some(6.0)),
    ),
    (
        "claude-sonnet-4",
        flat(3.0, 15.0, Some(0.3), Some(3.75), Some(6.0)),
    ),
    // Retired; last published rate kept so historical transcripts stay priced.
    (
        "claude-3-7-sonnet",
        flat(3.0, 15.0, Some(0.3), Some(3.75), Some(6.0)),
    ),
    (
        "claude-opus-4-8",
        flat(5.0, 25.0, Some(0.5), Some(6.25), Some(10.0)),
    ),
    (
        "claude-opus-4-7",
        flat(5.0, 25.0, Some(0.5), Some(6.25), Some(10.0)),
    ),
    (
        "claude-opus-4-6",
        flat(5.0, 25.0, Some(0.5), Some(6.25), Some(10.0)),
    ),
    (
        "claude-opus-4-5",
        flat(5.0, 25.0, Some(0.5), Some(6.25), Some(10.0)),
    ),
    (
        "claude-opus-4-1",
        flat(15.0, 75.0, Some(1.5), Some(18.75), Some(30.0)),
    ),
    (
        "claude-opus-4",
        flat(15.0, 75.0, Some(1.5), Some(18.75), Some(30.0)),
    ),
    (
        "claude-haiku-4-5",
        flat(1.0, 5.0, Some(0.1), Some(1.25), Some(2.0)),
    ),
    // Retired; last published rate kept so historical transcripts stay priced.
    (
        "claude-3-5-haiku",
        flat(0.8, 4.0, Some(0.08), Some(1.0), Some(1.6)),
    ),
    // OpenAI API, Standard tier: (input, output, cached input, 30m write) for
    // the short (≤272K) and long (>272K) context columns.
    (
        "gpt-6.2-astra",
        openai(
            (8.0, 40.0, Some(0.4), Some(10.0)),
            (16.0, 60.0, Some(0.8), Some(20.0)),
        ),
    ),
    (
        "gpt-6.2-sol",
        openai(
            (2.0, 10.0, Some(0.1), Some(2.5)),
            (4.0, 15.0, Some(0.2), Some(5.0)),
        ),
    ),
    (
        "gpt-6.1-sol",
        openai(
            (2.0, 10.0, Some(0.1), Some(2.5)),
            (4.0, 15.0, Some(0.2), Some(5.0)),
        ),
    ),
    (
        "gpt-6.1-terra",
        openai(
            (1.0, 5.0, Some(0.05), Some(1.25)),
            (2.0, 7.5, Some(0.1), Some(2.5)),
        ),
    ),
    (
        "gpt-6-astra",
        openai(
            (10.0, 50.0, Some(1.0), Some(12.5)),
            (20.0, 75.0, Some(2.0), Some(25.0)),
        ),
    ),
    (
        "gpt-6-sol",
        openai(
            (2.0, 10.0, Some(0.2), Some(2.5)),
            (4.0, 15.0, Some(0.4), Some(5.0)),
        ),
    ),
    (
        "gpt-6-luna",
        openai(
            (0.1, 0.5, Some(0.01), Some(0.125)),
            (0.2, 0.75, Some(0.02), Some(0.25)),
        ),
    ),
    (
        "gpt-6-cyber",
        openai(
            (20.0, 100.0, Some(2.0), Some(25.0)),
            (40.0, 150.0, Some(4.0), Some(50.0)),
        ),
    ),
    (
        "gpt-5.6-sol",
        openai(
            (5.0, 30.0, Some(0.5), Some(6.25)),
            (10.0, 45.0, Some(1.0), Some(12.5)),
        ),
    ),
    (
        "gpt-5.6-terra",
        openai(
            (2.0, 12.0, Some(0.2), Some(2.5)),
            (4.0, 18.0, Some(0.4), Some(5.0)),
        ),
    ),
    (
        "gpt-5.6-luna",
        openai(
            (0.2, 1.2, Some(0.02), Some(0.25)),
            (0.4, 1.8, Some(0.04), Some(0.5)),
        ),
    ),
    // Official alias at launch: gpt-5.6 routes to gpt-5.6-sol.
    (
        "gpt-5.6",
        openai(
            (5.0, 30.0, Some(0.5), Some(6.25)),
            (10.0, 45.0, Some(1.0), Some(12.5)),
        ),
    ),
    (
        "gpt-5.5-pro",
        openai((30.0, 180.0, None, None), (60.0, 270.0, None, None)),
    ),
    (
        "gpt-5.5",
        openai((5.0, 30.0, Some(0.5), None), (10.0, 45.0, Some(1.0), None)),
    ),
    (
        "gpt-5.4-pro",
        openai((30.0, 180.0, None, None), (60.0, 270.0, None, None)),
    ),
    (
        "gpt-5.4",
        openai((2.5, 15.0, Some(0.25), None), (5.0, 22.5, Some(0.5), None)),
    ),
    // Flat-rate OpenAI models (no long-context column published).
    ("gpt-5.4-mini", flat(0.75, 4.5, Some(0.075), None, None)),
    ("gpt-5.4-nano", flat(0.2, 1.25, Some(0.02), None, None)),
    ("gpt-5.3-codex", flat(1.75, 14.0, Some(0.175), None, None)),
    ("gpt-5.2-pro", flat(21.0, 168.0, None, None, None)),
    ("gpt-5.2", flat(1.75, 14.0, Some(0.175), None, None)),
    ("gpt-5.1", flat(1.25, 10.0, Some(0.125), None, None)),
    ("gpt-5-pro", flat(15.0, 120.0, None, None, None)),
    ("gpt-5-mini", flat(0.25, 2.0, Some(0.025), None, None)),
    ("gpt-5-nano", flat(0.05, 0.4, Some(0.005), None, None)),
    ("gpt-5", flat(1.25, 10.0, Some(0.125), None, None)),
    ("gpt-4.1-mini", flat(0.4, 1.6, Some(0.1), None, None)),
    ("gpt-4.1", flat(2.0, 8.0, Some(0.5), None, None)),
    ("gpt-4o-mini", flat(0.15, 0.6, Some(0.075), None, None)),
    ("gpt-4o", flat(2.5, 10.0, Some(1.25), None, None)),
    ("o3-pro", flat(20.0, 80.0, None, None, None)),
    ("o3", flat(2.0, 8.0, Some(0.5), None, None)),
    // Google Gemini Developer API, Paid tier Standard text-token rates. Gemini
    // bills explicit-cache storage separately by token-hour and Gemini 4 uses
    // implicit caching only; the CLI log has no storage usage, so no
    // cache-write/storage rate is invented here.
    ("gemini-4-carbon", flat(4.0, 20.0, Some(0.2), None, None)),
    ("gemini-4-neon", flat(3.0, 15.0, Some(0.15), None, None)),
    ("gemini-4-hydrogen", flat(1.5, 7.5, Some(0.075), None, None)),
    // Deprecated: from 2026-12-15 requests route to gemini-4-carbon at its rates.
    ("gemini-4-argon", flat(4.0, 20.0, Some(0.2), None, None)),
    // Standard (post-promotion) Flash rates; the promotion is in DATED.
    ("gemini-3.8-flash", flat(1.5, 7.5, Some(0.15), None, None)),
    ("gemini-3.6-flash", flat(1.5, 7.5, Some(0.15), None, None)),
    (
        "gemini-3.5-flash-lite",
        flat(0.3, 2.5, Some(0.03), None, None),
    ),
    // Deprecated 2026-10-08 (requests route to gemini-3.6-flash; see DATED).
    ("gemini-3.5-flash", flat(1.5, 9.0, Some(0.15), None, None)),
    (
        "gemini-3.1-pro-preview-customtools",
        tiered(
            2.0,
            12.0,
            Some(0.2),
            None,
            None,
            LongContextPricing {
                input_threshold: 200_000,
                input: 4.0,
                output: 18.0,
                cache_read: Some(0.4),
                cache_write_5m: None,
                cache_write_1h: None,
            },
        ),
    ),
    (
        "gemini-3.1-pro-preview",
        tiered(
            2.0,
            12.0,
            Some(0.2),
            None,
            None,
            LongContextPricing {
                input_threshold: 200_000,
                input: 4.0,
                output: 18.0,
                cache_read: Some(0.4),
                cache_write_5m: None,
                cache_write_1h: None,
            },
        ),
    ),
];

/// Official time-limited prices, consulted before [`SNAPSHOT`] for requests
/// whose UTC date falls inside the window (see docs/pricing.md for sources).
pub const DATED: &[DatedPricing] = &[
    // Gemini 3.8 Flash launched 2026-09-02 at this price, which Google lists
    // "through December 31, 2026"; the standard rate applies from 2027-01-01.
    DatedPricing {
        key: "gemini-3.8-flash",
        from: None,
        until: Some(date(2026, 12, 31)),
        pricing: Some(flat(0.75, 3.75, Some(0.075), None, None)),
    },
    // Gemini 3.6 Flash launched 2026-07-21 at $1.50/$7.50 and moved to the
    // shared Flash promotion on 2026-08-13 (the day Gemini 3.7 Flash launched
    // with an introductory price through 2026-12-31).
    DatedPricing {
        key: "gemini-3.6-flash",
        from: Some(date(2026, 8, 13)),
        until: Some(date(2026, 12, 31)),
        pricing: Some(flat(0.75, 3.75, Some(0.075), None, None)),
    },
    // gemini-3.5-flash requests route to gemini-3.6-flash from 2026-10-08 and
    // no rate is published for the legacy id after that.
    DatedPricing {
        key: "gemini-3.5-flash",
        from: Some(date(2026, 10, 8)),
        until: None,
        pricing: None,
    },
    // Gemini 4 Carbon: introductory $2/$10 from launch (2026-11-10) through
    // 2026-11-30. No introductory cache rate was published, so a request that
    // read cached tokens in this window is unpriced.
    DatedPricing {
        key: "gemini-4-carbon",
        from: None,
        until: Some(date(2026, 11, 30)),
        pricing: Some(flat(2.0, 10.0, None, None, None)),
    },
    // Gemini 4 Argon's introductory period also ended 2026-11-30, but its
    // introductory rates were not published.
    DatedPricing {
        key: "gemini-4-argon",
        from: None,
        until: Some(date(2026, 11, 30)),
        pricing: None,
    },
];

/// Anthropic fast-mode rates (official "Fast mode pricing" table). Fast mode
/// stacks with the model's cache multipliers, so cache rates are the model's
/// published multipliers applied to the fast input price: Fable/Mythos 5.2 read
/// 0.025x, Opus 5.5 read 0.05x, Opus 5 read 0.1x; writes 1.25x (5m) / 2x (1h).
pub const FAST_MODE: &[(&str, ModelPricing)] = &[
    (
        "claude-fable-5-2",
        flat(16.0, 80.0, Some(0.4), Some(20.0), Some(32.0)),
    ),
    (
        "claude-mythos-5-2",
        flat(16.0, 80.0, Some(0.4), Some(20.0), Some(32.0)),
    ),
    (
        "claude-opus-5-5",
        flat(8.0, 40.0, Some(0.4), Some(10.0), Some(16.0)),
    ),
    (
        "claude-opus-5",
        flat(10.0, 50.0, Some(1.0), Some(12.5), Some(20.0)),
    ),
];

/// Anthropic's published multiplier for `inference_geo: "us"` (Claude 4.6 and
/// later; applies to every token category, including long-context rows).
pub const US_INFERENCE_MULTIPLIER: f64 = 1.1;

/// Billing-mode variants an adapter can attach to a model id.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Variants {
    fast: bool,
    us: bool,
}

/// Attach billing-mode variants to a model id: `claude-opus-5-5[fast]`,
/// `claude-opus-5-5[us]`, `claude-opus-5-5[fast,us]`. Adapters use this when
/// the agent log reports Anthropic fast mode (`usage.speed == "fast"`) or US-only
/// inference (`usage.inference_geo == "us"`), so those requests are priced at
/// their published rates and show up as their own model rows.
pub fn with_variants(model: &str, fast: bool, us: bool) -> String {
    match (fast, us) {
        (false, false) => model.to_string(),
        (true, false) => format!("{model}[fast]"),
        (false, true) => format!("{model}[us]"),
        (true, true) => format!("{model}[fast,us]"),
    }
}

/// Split a normalized model id into its base and variants. `None` for a
/// malformed or unknown variant — those requests are unpriced, never guessed.
fn split_variants(model: &str) -> Option<(&str, Variants)> {
    let Some(open) = model.find('[') else {
        return Some((model, Variants::default()));
    };
    let inner = model[open + 1..].strip_suffix(']')?;
    let mut variants = Variants::default();
    for tag in inner.split(',').map(str::trim) {
        match tag {
            "fast" => variants.fast = true,
            "us" => variants.us = true,
            _ => return None,
        }
    }
    Some((&model[..open], variants))
}

/// Lower-case and strip provider/API prefixes so matching is provider-agnostic.
/// GitHub Copilot spells Claude versions with dots (`claude-opus-4.6`); those
/// are mapped to Anthropic's hyphenated ids. Shared by every lookup path so
/// embedded and override matching behave identically.
fn normalize_model(model: &str) -> String {
    let mut m = model.trim().to_ascii_lowercase();
    for prefix in [
        "publishers/google/models/",
        "anthropic/",
        "us.anthropic.",
        "global.anthropic.",
        "anthropic.",
        "openai/",
        "google/",
        "gemini/",
        "models/",
    ] {
        if let Some(rest) = m.strip_prefix(prefix) {
            m = rest.to_string();
            break;
        }
    }
    if m.starts_with("claude-") && m.contains('.') {
        m = m.replace('.', "-");
    }
    m
}

/// Exact match, or `<key>-YYYYMMDD` / `<key>@YYYYMMDD`. A bare numeric suffix
/// like `-8` is a DIFFERENT model generation and must not match.
/// TODO(scope): Bedrock-style `...-v1:0` suffixes are not recognized yet.
fn key_matches(model: &str, key: &str) -> bool {
    match model.strip_prefix(key) {
        None => false,
        Some("") => true,
        Some(rest) => {
            (rest.starts_with('-') || rest.starts_with('@'))
                && rest.len() == 9
                && rest[1..].chars().all(|c| c.is_ascii_digit())
        }
    }
}

/// Longest matching key in a `(key, price)` table.
fn longest<'a, K: AsRef<str>>(
    table: &'a [(K, ModelPricing)],
    model: &str,
) -> Option<&'a ModelPricing> {
    table
        .iter()
        .filter(|(key, _)| key_matches(model, key.as_ref()))
        .max_by_key(|(key, _)| key.as_ref().len()) // sonnet-4-5 over sonnet-4
        .map(|(_, p)| p)
}

/// Embedded price of a variant-free, normalized model id on `day`: an official
/// dated window when one covers the day, else the snapshot row. `Err(())` means
/// "a dated window covers this day but its rate was not published".
fn embedded_base(model: &str, day: Option<Date>) -> Result<Option<ModelPricing>, ()> {
    if let Some(day) = day {
        let window = DATED
            .iter()
            .filter(|w| key_matches(model, w.key) && w.contains(day))
            .max_by_key(|w| w.key.len());
        if let Some(window) = window {
            return window.pricing.map(Some).ok_or(());
        }
    }
    Ok(longest(SNAPSHOT, model).copied())
}

/// Apply billing variants to a resolved base price.
fn apply_variants(base_model: &str, base: ModelPricing, v: Variants) -> Option<ModelPricing> {
    let mut price = if v.fast {
        *longest(FAST_MODE, base_model)?
    } else {
        base
    };
    if v.us {
        // The geo multiplier is an Anthropic billing rule; elsewhere it is unknown.
        if !base_model.starts_with("claude-") {
            return None;
        }
        price = price.scaled(US_INFERENCE_MULTIPLIER);
    }
    Some(price)
}

/// The UTC civil date a request falls on (dated windows are UTC-date bounded).
fn utc_day(ts: Timestamp) -> Date {
    ts.to_zoned(TimeZone::UTC).date()
}

/// Find the current (undated) price for a model id, tolerating known
/// provider/API prefixes, dated release suffixes and `[variant]` suffixes.
/// Returns `None` for unknown models — callers must surface that, not guess.
pub fn lookup(model: &str) -> Option<ModelPricing> {
    lookup_on(model, None)
}

/// Price for a model id on a UTC date: an official dated window wins inside its
/// range. `day = None` (no timestamp) uses the snapshot's current rate.
pub fn lookup_on(model: &str, day: Option<Date>) -> Option<ModelPricing> {
    let m = normalize_model(model);
    let (base_model, variants) = split_variants(&m)?;
    let base = embedded_base(base_model, day).ok()??;
    apply_variants(base_model, base, variants)
}

/// Cost of one request's usage in USD at the current snapshot rate, or `None`
/// when the model is unknown / unpriced. Unknown usage fields contribute nothing
/// (absence ≠ zero — the result is a lower bound, and aggregation reports
/// incompleteness separately).
pub fn cost_usd(model: Option<&str>, usage: &Usage) -> Option<f64> {
    price_usage(&lookup(model?)?, usage)
}

/// Like [`cost_usd`], priced at the rate in effect on the request's UTC date.
pub fn cost_usd_at(model: Option<&str>, usage: &Usage, ts: Option<Timestamp>) -> Option<f64> {
    price_usage(&lookup_on(model?, ts.map(utc_day))?, usage)
}

/// Select the applicable base or long-context tier for one request.
pub(crate) fn effective_pricing(p: &ModelPricing, usage: &Usage) -> EffectivePricing {
    // Provider long-context thresholds apply to the whole known prompt, including
    // cached reads and writes. Missing fields remain a lower bound (§8.5).
    let prompt_tokens = usage
        .input
        .unwrap_or(0)
        .saturating_add(usage.cache_read.unwrap_or(0))
        .saturating_add(usage.cache_creation.unwrap_or(0));
    let long = p
        .long_context
        .filter(|tier| prompt_tokens > tier.input_threshold);
    EffectivePricing {
        input: long.map_or(p.input, |tier| tier.input),
        output: long.map_or(p.output, |tier| tier.output),
        cache_read: long.map_or(p.cache_read, |tier| tier.cache_read),
        cache_write_5m: long.map_or(p.cache_write_5m, |tier| tier.cache_write_5m),
        cache_write_1h: long.map_or(p.cache_write_1h, |tier| tier.cache_write_1h),
    }
}

fn price_usage(p: &ModelPricing, usage: &Usage) -> Option<f64> {
    let rates = effective_pricing(p, usage);

    // A nonzero token category with no published rate makes the whole request
    // unpriced. Zero/absent usage needs no rate and contributes zero.
    let per_m = |tokens: Option<u64>, rate: Option<f64>| -> Option<f64> {
        match (tokens.unwrap_or(0), rate) {
            (0, _) => Some(0.0),
            (n, Some(r)) => Some(n as f64 * r / 1e6),
            (_, None) => None,
        }
    };

    let mut cost = per_m(usage.input, Some(rates.input))?
        + per_m(usage.output, Some(rates.output))?
        // Thinking tokens bill at the output rate when an agent reports them.
        + per_m(usage.thinking, Some(rates.output))?
        + per_m(usage.cache_read, rates.cache_read)?;

    // Cache writes: use the per-TTL split when reported; otherwise assume the
    // provider's default/unsplit rate (`cache_write_5m`). We never derive a 1h
    // rate for providers that do not publish that dimension.
    cost += match (usage.cache_creation_5m, usage.cache_creation_1h) {
        (None, None) => per_m(usage.cache_creation, rates.cache_write_5m)?,
        (m5, h1) => per_m(m5, rates.cache_write_5m)? + per_m(h1, rates.cache_write_1h)?,
    };
    Some(cost)
}

/// A pricing lookup layering optional runtime `overrides` over the embedded
/// tables. Pure and owned — no global state (CLAUDE.md §9). The binary builds
/// one (from the `--refresh-pricing` cache / config) and threads it into the
/// analysis passes; [`PricingTable::embedded`] is identical to the free
/// [`lookup_on`] / [`cost_usd_at`], so an empty table never changes a number.
#[derive(Debug, Clone, Default)]
pub struct PricingTable {
    /// `(model-id-prefix, price)`, matched with the same prefix / longest-wins rule
    /// as the snapshot and consulted BEFORE the embedded tables (so an explicit
    /// override wins, including over a dated official window).
    overrides: Vec<(String, ModelPricing)>,
}

impl PricingTable {
    /// Embedded tables only — no overrides (identical to the free functions).
    pub fn embedded() -> Self {
        Self::default()
    }

    /// Embedded tables plus the given overrides. Keys are normalized identically
    /// to lookup input; overrides take precedence over the embedded tables.
    pub fn with_overrides(overrides: Vec<(String, ModelPricing)>) -> Self {
        let overrides = overrides
            .into_iter()
            .map(|(k, p)| (normalize_model(&k), p))
            .collect();
        Self { overrides }
    }

    /// Number of override entries (for the refresh report).
    pub fn override_count(&self) -> usize {
        self.overrides.len()
    }

    /// Current (undated) price of a model. `None` is still surfaced for unknown
    /// models, never guessed.
    pub fn lookup(&self, model: &str) -> Option<ModelPricing> {
        self.lookup_on(model, None)
    }

    /// Price of a model on a UTC date: overrides first (longest prefix wins),
    /// then an official dated window, then the snapshot; variants applied last.
    pub fn lookup_on(&self, model: &str, day: Option<Date>) -> Option<ModelPricing> {
        let m = normalize_model(model);
        let (base_model, variants) = split_variants(&m)?;
        let base = match longest(&self.overrides, base_model) {
            Some(p) => *p,
            None => embedded_base(base_model, day).ok()??,
        };
        apply_variants(base_model, base, variants)
    }

    /// Price of a model for a request made at `ts` (UTC date of the timestamp).
    pub fn lookup_at(&self, model: &str, ts: Option<Timestamp>) -> Option<ModelPricing> {
        self.lookup_on(model, ts.map(utc_day))
    }

    /// Cost of one request's usage at the current rate, or `None` when unpriced.
    pub fn cost_usd(&self, model: Option<&str>, usage: &Usage) -> Option<f64> {
        price_usage(&self.lookup(model?)?, usage)
    }

    /// Cost of one request made at `ts`, using the rate in effect that UTC day.
    pub fn cost_usd_at(
        &self,
        model: Option<&str>,
        usage: &Usage,
        ts: Option<Timestamp>,
    ) -> Option<f64> {
        price_usage(&self.lookup_at(model?, ts)?, usage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: &str) -> Option<Timestamp> {
        Some(format!("{day}T12:00:00Z").parse().unwrap())
    }

    #[test]
    fn dated_release_suffixes_match() {
        assert!(lookup("claude-sonnet-4-5-20250929").is_some());
        assert!(lookup("claude-haiku-4-5-20251001").is_some());
        assert!(lookup("anthropic/claude-sonnet-4-5").is_some());
        // Longest prefix wins: 4-5 pricing, not 4.
        assert_eq!(lookup("claude-sonnet-4-5").map(|p| p.input), Some(3.0));
        assert!(lookup("claude-sonnet-4-5-202509290").is_none());
        assert!(lookup("claude-sonnet-4-5-2025092").is_none());
    }

    #[test]
    fn known_provider_prefixes_and_override_keys_normalize() {
        for model in [
            "openai/gpt-5.6-sol",
            "google/gemini-3.6-flash",
            "gemini/gemini-3.6-flash",
            "models/gemini-3.6-flash",
            "publishers/google/models/gemini-3.6-flash",
            "global.anthropic.claude-fable-5-2",
            "anthropic.claude-opus-5-5",
        ] {
            assert!(lookup(model).is_some(), "provider-qualified id: {model}");
        }

        let custom = flat(0.01, 0.02, None, None, None);
        let table = PricingTable::with_overrides(vec![("openai/gpt-5.6-sol".to_owned(), custom)]);
        assert_eq!(table.lookup("gpt-5.6-sol"), Some(custom));
    }

    /// GitHub Copilot spells Claude versions with dots; they price as the
    /// hyphenated Anthropic id, and an unknown suffix still stays unpriced.
    #[test]
    fn copilot_dotted_claude_ids_normalize() {
        assert_eq!(lookup("claude-opus-4.6"), lookup("claude-opus-4-6"));
        assert_eq!(lookup("claude-sonnet-4.5"), lookup("claude-sonnet-4-5"));
        assert!(lookup("claude-opus-4.6").is_some());
        assert!(lookup("claude-opus-4.6-fast").is_none());
    }

    #[test]
    fn unknown_models_are_never_guessed() {
        // A newer generation must NOT silently take an existing generation's price
        // (a bare numeric suffix is a different model, even when the base exists).
        assert!(lookup("claude-opus-4-9").is_none()); // not claude-opus-4
        assert!(lookup("claude-opus-5-0").is_none());
        assert!(lookup("claude-opus-5-1").is_none());
        assert!(lookup("claude-fable-6").is_none());
        assert!(lookup("claude-haiku-5").is_none());
        assert!(lookup("<synthetic>").is_none());
        assert!(lookup("gpt-yolo").is_none());
        assert!(lookup("gpt-6").is_none());
        assert!(
            lookup("gpt-5.2-codex").is_none(),
            "not on the official page"
        );
        assert!(lookup("gpt-5-codex").is_none());
        assert!(
            lookup("codex-auto-review").is_none(),
            "private product alias"
        );
        // Mutable aliases and modality-dependent models are not silently pinned
        // to whichever target/rate happens to be current today.
        assert!(lookup("gemini-flash-latest").is_none());
        assert!(lookup("gemini-3-flash-preview").is_none());
        assert!(lookup("gemini-3.1-flash-lite").is_none());
        assert!(lookup("gemini-3.7-flash").is_none());
    }

    #[test]
    fn current_models_from_official_snapshot_are_priced() {
        // Exact standard rates from the providers' official tables, refreshed
        // 2026-12-09. These also guard model-generation boundaries.
        type Row = (
            &'static str,
            f64,
            f64,
            Option<f64>,
            Option<f64>,
            Option<f64>,
        );
        let expected: [Row; 36] = [
            (
                "claude-fable-5-2",
                8.0,
                40.0,
                Some(0.2),
                Some(10.0),
                Some(16.0),
            ),
            (
                "claude-mythos-5-2",
                8.0,
                40.0,
                Some(0.2),
                Some(10.0),
                Some(16.0),
            ),
            (
                "claude-fable-5-1",
                10.0,
                50.0,
                Some(0.25),
                Some(12.5),
                Some(20.0),
            ),
            (
                "claude-mythos-5-1",
                10.0,
                50.0,
                Some(0.25),
                Some(12.5),
                Some(20.0),
            ),
            (
                "claude-fable-5",
                10.0,
                50.0,
                Some(1.0),
                Some(12.5),
                Some(20.0),
            ),
            (
                "claude-mythos-5",
                10.0,
                50.0,
                Some(1.0),
                Some(12.5),
                Some(20.0),
            ),
            (
                "claude-opus-5-5",
                4.0,
                20.0,
                Some(0.2),
                Some(5.0),
                Some(8.0),
            ),
            (
                "claude-opus-5",
                5.0,
                25.0,
                Some(0.5),
                Some(6.25),
                Some(10.0),
            ),
            (
                "claude-sonnet-5-5",
                2.0,
                10.0,
                Some(0.1),
                Some(2.5),
                Some(4.0),
            ),
            (
                "claude-sonnet-5",
                2.0,
                10.0,
                Some(0.2),
                Some(2.5),
                Some(4.0),
            ),
            (
                "claude-haiku-5-5",
                0.1,
                0.5,
                Some(0.01),
                Some(0.125),
                Some(0.2),
            ),
            (
                "claude-opus-4-8",
                5.0,
                25.0,
                Some(0.5),
                Some(6.25),
                Some(10.0),
            ),
            (
                "claude-sonnet-4-6",
                3.0,
                15.0,
                Some(0.3),
                Some(3.75),
                Some(6.0),
            ),
            (
                "claude-haiku-4-5",
                1.0,
                5.0,
                Some(0.1),
                Some(1.25),
                Some(2.0),
            ),
            ("gpt-6.2-astra", 8.0, 40.0, Some(0.4), Some(10.0), None),
            ("gpt-6.2-sol", 2.0, 10.0, Some(0.1), Some(2.5), None),
            ("gpt-6.1-sol", 2.0, 10.0, Some(0.1), Some(2.5), None),
            ("gpt-6.1-terra", 1.0, 5.0, Some(0.05), Some(1.25), None),
            ("gpt-6-astra", 10.0, 50.0, Some(1.0), Some(12.5), None),
            ("gpt-6-sol", 2.0, 10.0, Some(0.2), Some(2.5), None),
            ("gpt-6-luna", 0.1, 0.5, Some(0.01), Some(0.125), None),
            ("gpt-5.6-sol", 5.0, 30.0, Some(0.5), Some(6.25), None),
            ("gpt-5.6-luna", 0.2, 1.2, Some(0.02), Some(0.25), None),
            ("gpt-5.5", 5.0, 30.0, Some(0.5), None, None),
            ("gpt-5.5-pro", 30.0, 180.0, None, None, None),
            ("gpt-5.3-codex", 1.75, 14.0, Some(0.175), None, None),
            ("gpt-5.2", 1.75, 14.0, Some(0.175), None, None),
            ("gpt-5", 1.25, 10.0, Some(0.125), None, None),
            ("gpt-5-mini", 0.25, 2.0, Some(0.025), None, None),
            ("gpt-4.1", 2.0, 8.0, Some(0.5), None, None),
            ("o3", 2.0, 8.0, Some(0.5), None, None),
            ("gemini-4-carbon", 4.0, 20.0, Some(0.2), None, None),
            ("gemini-4-neon", 3.0, 15.0, Some(0.15), None, None),
            ("gemini-4-hydrogen", 1.5, 7.5, Some(0.075), None, None),
            ("gemini-3.8-flash", 1.5, 7.5, Some(0.15), None, None),
            ("gemini-3.5-flash-lite", 0.3, 2.5, Some(0.03), None, None),
        ];
        for (model, input, output, read, write_5m, write_1h) in expected {
            let actual = lookup(model).unwrap_or_else(|| panic!("missing {model}"));
            assert_eq!(actual.input, input, "{model} input");
            assert_eq!(actual.output, output, "{model} output");
            assert_eq!(actual.cache_read, read, "{model} cache read");
            assert_eq!(actual.cache_write_5m, write_5m, "{model} cache write");
            assert_eq!(actual.cache_write_1h, write_1h, "{model} 1h write");
        }
        // Generation boundaries: 5.5 is NOT 5, and gpt-6-sol is NOT gpt-6.1-sol.
        assert_ne!(lookup("claude-opus-5-5"), lookup("claude-opus-5"));
        assert_ne!(lookup("gpt-6-sol"), lookup("gpt-6.1-sol"));
    }

    #[test]
    fn provider_long_context_thresholds_are_applied() {
        let short = Usage {
            input: Some(272_000),
            output: Some(1_000_000),
            ..Usage::default()
        };
        let long = Usage {
            input: Some(272_001),
            output: Some(1_000_000),
            ..Usage::default()
        };
        let short_cost = cost_usd(Some("gpt-5.6-sol"), &short).unwrap();
        let long_cost = cost_usd(Some("gpt-5.6-sol"), &long).unwrap();
        assert!((short_cost - 31.36).abs() < 1e-9, "got {short_cost}");
        assert!((long_cost - 47.72001).abs() < 1e-9, "got {long_cost}");

        // GPT-6.2 Sol: 272,001 input at $4 + 1M output at $15.
        let gpt6_cost = cost_usd(Some("gpt-6.2-sol"), &long).unwrap();
        assert!((gpt6_cost - 16.088004).abs() < 1e-9, "got {gpt6_cost}");

        let gemini_long = Usage {
            input: Some(200_001),
            output: Some(1_000_000),
            ..Usage::default()
        };
        let gemini_cost = cost_usd(Some("gemini-3.1-pro-preview"), &gemini_long).unwrap();
        assert!((gemini_cost - 18.800004).abs() < 1e-9, "got {gemini_cost}");

        let gemini_boundary = Usage {
            input: Some(199_000),
            cache_read: Some(1_000),
            output: Some(1_000_000),
            ..Usage::default()
        };
        let boundary_cost =
            cost_usd(Some("gemini-3.1-pro-preview-customtools"), &gemini_boundary).unwrap();
        assert!(
            (boundary_cost - 12.3982).abs() < 1e-9,
            "got {boundary_cost}"
        );

        let gemini_crossed_by_cache = Usage {
            input: Some(199_000),
            cache_read: Some(1_001),
            output: Some(1_000_000),
            ..Usage::default()
        };
        let crossed_cost = cost_usd(
            Some("gemini-3.1-pro-preview-customtools"),
            &gemini_crossed_by_cache,
        )
        .unwrap();
        assert!(
            (crossed_cost - 18.7964004).abs() < 1e-9,
            "got {crossed_cost}"
        );
    }

    /// Haiku 5.5's higher row starts strictly above 100,000 prompt tokens, and
    /// cache reads/writes count toward the prompt.
    #[test]
    fn haiku_5_5_prompt_tier_switches_above_100k() {
        let at_limit = Usage {
            input: Some(60_000),
            cache_read: Some(40_000),
            output: Some(1_000_000),
            ..Usage::default()
        };
        let cost = cost_usd(Some("claude-haiku-5-5"), &at_limit).unwrap();
        // 60K × $0.10 + 40K × $0.01 + 1M × $0.50
        assert!((cost - 0.5064).abs() < 1e-9, "got {cost}");

        let over = Usage {
            cache_creation: Some(1),
            ..at_limit
        };
        let cost = cost_usd(Some("claude-haiku-5-5"), &over).unwrap();
        // 60K × $0.50 + 40K × $0.05 + 1 × $0.625 (5m) + 1M × $2.50
        assert!((cost - 2.532000625).abs() < 1e-9, "got {cost}");
    }

    /// Official promotional and introductory windows apply by request date and
    /// never leak outside their range.
    #[test]
    fn dated_windows_apply_by_utc_date() {
        let usage = Usage {
            input: Some(1_000_000),
            output: Some(1_000_000),
            ..Usage::default()
        };
        let cost = |model: &str, day: &str| cost_usd_at(Some(model), &usage, at(day));

        // Gemini 3.8 Flash promotion ends 2026-12-31; standard from 2027-01-01.
        assert_eq!(cost("gemini-3.8-flash", "2026-12-31"), Some(4.5));
        assert_eq!(cost("gemini-3.8-flash", "2027-01-01"), Some(9.0));
        // Gemini 3.6 Flash: launch price, then the shared promotion.
        assert_eq!(cost("gemini-3.6-flash", "2026-08-12"), Some(9.0));
        assert_eq!(cost("gemini-3.6-flash", "2026-08-13"), Some(4.5));
        assert_eq!(cost("gemini-3.6-flash", "2027-01-01"), Some(9.0));
        // Undated requests use the snapshot (standard) rate.
        assert_eq!(cost_usd(Some("gemini-3.8-flash"), &usage), Some(9.0));
        // Gemini 4 Carbon introductory price through 2026-11-30.
        assert_eq!(cost("gemini-4-carbon", "2026-11-30"), Some(12.0));
        assert_eq!(cost("gemini-4-carbon", "2026-12-01"), Some(24.0));
        // An introductory cache rate was not published: cached reads in the
        // window make the request unpriced instead of borrowing the later rate.
        let cached = Usage {
            cache_read: Some(10),
            ..usage
        };
        assert_eq!(
            cost_usd_at(Some("gemini-4-carbon"), &cached, at("2026-11-20")),
            None
        );
        // Unpublished introductory rates and routed legacy ids stay unpriced.
        assert_eq!(cost("gemini-4-argon", "2026-11-30"), None);
        assert_eq!(cost("gemini-4-argon", "2026-12-01"), Some(24.0));
        assert_eq!(cost("gemini-3.5-flash", "2026-10-07"), Some(10.5));
        assert_eq!(cost("gemini-3.5-flash", "2026-10-08"), None);
    }

    /// Anthropic fast mode and US-only inference are priced from the published
    /// tables; unknown variants and unsupported combinations are never guessed.
    #[test]
    fn billing_variants_use_published_rates() {
        assert_eq!(
            with_variants("claude-opus-5-5", false, false),
            "claude-opus-5-5"
        );
        assert_eq!(
            with_variants("claude-opus-5-5", true, true),
            "claude-opus-5-5[fast,us]"
        );

        let fast = lookup("claude-opus-5-5[fast]").unwrap();
        assert_eq!(
            (fast.input, fast.output, fast.cache_read),
            (8.0, 40.0, Some(0.4))
        );
        assert_eq!(
            lookup("claude-fable-5-2[fast]").map(|p| p.output),
            Some(80.0)
        );
        assert_eq!(lookup("claude-opus-5[fast]").map(|p| p.input), Some(10.0));

        let us = lookup("claude-opus-5-5[us]").unwrap();
        assert!((us.input - 4.4).abs() < 1e-12 && (us.output - 22.0).abs() < 1e-12);
        let both = lookup("claude-opus-5-5[fast,us]").unwrap();
        assert!((both.input - 8.8).abs() < 1e-12);
        // US multiplier also scales Haiku 5.5's over-100K row.
        let haiku = lookup("claude-haiku-5-5[us]").unwrap();
        let long = haiku.long_context.unwrap();
        assert!((long.input - 0.55).abs() < 1e-12);

        assert!(lookup("claude-sonnet-5-5[fast]").is_none(), "no fast mode");
        assert!(lookup("gpt-6-luna[us]").is_none(), "Anthropic-only rule");
        assert!(lookup("claude-opus-5-5[1m]").is_none(), "unknown variant");
        assert!(lookup("claude-opus-5-5[fast").is_none(), "malformed");
    }

    #[test]
    fn overrides_win_over_dated_windows_and_variants_still_apply() {
        let custom = flat(1.0, 2.0, Some(0.1), None, None);
        let table = PricingTable::with_overrides(vec![
            ("gemini-3.8-flash".to_owned(), custom),
            (
                "claude-opus-5-5".to_owned(),
                flat(1.0, 1.0, None, None, None),
            ),
        ]);
        let day = Some(date(2026, 12, 1));
        assert_eq!(table.lookup_on("gemini-3.8-flash", day), Some(custom));
        // Fast mode always uses the published fast row.
        assert_eq!(
            table.lookup("claude-opus-5-5[fast]").map(|p| p.input),
            Some(8.0)
        );
        // Embedded table matches the free functions exactly.
        let embedded = PricingTable::embedded();
        assert_eq!(
            embedded.lookup_on("gemini-3.8-flash", day),
            lookup_on("gemini-3.8-flash", day)
        );
    }

    #[test]
    fn missing_provider_rate_never_becomes_a_guess() {
        let unsupported_gemini_cache_write = Usage {
            cache_creation: Some(1_000),
            ..Usage::default()
        };
        assert_eq!(
            cost_usd(Some("gemini-3.6-flash"), &unsupported_gemini_cache_write),
            None,
            "Gemini cache storage is token-hour billing, not an Anthropic-style write rate"
        );
        // Flat-rate OpenAI models publish no cache-write price.
        assert_eq!(
            cost_usd(Some("gpt-5.2"), &unsupported_gemini_cache_write),
            None
        );
    }

    #[test]
    fn cache_ttls_price_differently() {
        let split = Usage {
            cache_creation: Some(1_000_000),
            cache_creation_5m: Some(0),
            cache_creation_1h: Some(1_000_000),
            ..Usage::default()
        };
        // 1h write on sonnet-4-5 = $6/M, not the 5m $3.75/M.
        let cost = cost_usd(Some("claude-sonnet-4-5"), &split).unwrap();
        assert!((cost - 6.0).abs() < 1e-9, "got {cost}");

        let unsplit = Usage {
            cache_creation: Some(1_000_000),
            ..Usage::default()
        };
        let cost = cost_usd(Some("claude-sonnet-4-5"), &unsplit).unwrap();
        assert!(
            (cost - 3.75).abs() < 1e-9,
            "unsplit assumes 5m rate, got {cost}"
        );
    }

    #[test]
    fn cost_traces_to_unit_prices() {
        let usage = Usage {
            input: Some(1_000_000),
            output: Some(1_000_000),
            cache_read: Some(1_000_000),
            ..Usage::default()
        };
        let cost = cost_usd(Some("claude-haiku-4-5"), &usage).unwrap();
        assert!((cost - (1.0 + 5.0 + 0.10)).abs() < 1e-9);
        assert_eq!(cost_usd(None, &usage), None);

        // Cross-check against Claude Code's own recorded cost for a real
        // Sonnet 5.5 request shape: 2 input, 268 output, 33,454 1h writes.
        let sonnet = Usage {
            input: Some(2),
            output: Some(268),
            cache_creation: Some(33_454),
            cache_creation_5m: Some(0),
            cache_creation_1h: Some(33_454),
            cache_read: Some(0),
            thinking: None,
        };
        let cost = cost_usd(Some("claude-sonnet-5-5"), &sonnet).unwrap();
        assert!((cost - 0.1365).abs() < 1e-12, "got {cost}");
    }
}
