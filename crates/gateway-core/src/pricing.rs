//! Request cost from the token usage a provider reports and the prices in
//! `[pricing]`, or else in the list built in.
//!
//! Money is never floating point: a price is parsed once into integer
//! pico-USD per token (a price per million tokens with at most six decimals
//! is an exact integer), and a cost is a checked `u64` sum that fails closed.

use std::{fmt, sync::LazyLock};

use crate::{config::Provider, policy::ModelPattern, usage::Usage};

/// Pico-USD (10^-12 USD) per token, or a cost in pico-USD.
pub type Pico = u64;

/// Most `[[pricing.prices]]` entries.
pub(crate) const MAX_PRICE_ENTRIES: usize = 256;
/// Most tiers per entry.
pub(crate) const MAX_TIERS: usize = 8;

/// Prices for one set of models, per token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prices {
    /// Per uncached input token.
    pub input: Pico,
    /// Per output token, reasoning tokens included.
    pub output: Pico,
    /// Per input token read from the prompt cache; `None` leaves cache
    /// reads unpriced, and the cost partial.
    pub cache_read: Option<Pico>,
    /// Per token written to the cache for the provider's shorter lifetime, 5
    /// minutes at Anthropic and 30 at OpenAI; `None` as for reads.
    pub cache_write: Option<Pico>,
    /// Per token written for the longer one, an hour at Anthropic and 12 at
    /// OpenAI; `None` as for reads.
    pub cache_write_long: Option<Pico>,
}

/// Prices that change above a prompt length; unset fields inherit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tier {
    /// Applies when the prompt (input plus cache reads and writes) is longer.
    pub above_prompt_tokens: u64,
    /// [`Prices::input`] above the threshold.
    pub input: Option<Pico>,
    /// [`Prices::output`] above the threshold.
    pub output: Option<Pico>,
    /// [`Prices::cache_read`] above the threshold.
    pub cache_read: Option<Pico>,
    /// [`Prices::cache_write`] above the threshold.
    pub cache_write: Option<Pico>,
    /// [`Prices::cache_write_long`] above the threshold.
    pub cache_write_long: Option<Pico>,
}

/// One `[[pricing.prices]]` entry.
#[derive(Debug, Clone)]
pub struct PriceEntry {
    /// The models it prices, as patterns.
    pub models: Box<[ModelPattern]>,
    /// Upstream ids the entry is limited to; empty: every upstream.
    /// Providers and regions can price the same model differently.
    pub upstreams: Box<[Box<str>]>,
    /// Prices up to the first tier.
    pub prices: Prices,
    /// Sorted by threshold, ascending.
    pub tiers: Box<[Tier]>,
}

/// `[pricing]`, or the list built in: a versioned price table.
#[derive(Debug, Clone)]
pub struct Pricing {
    /// `pricing.version`, else a hash of the entries (`content_version`).
    pub version: Box<str>,
    /// In config order; [`find`] picks one.
    pub entries: Box<[PriceEntry]>,
}

/// The list built in: what Anthropic and OpenAI charge.
static LIST: LazyLock<Option<Pricing>> =
    LazyLock::new(|| read_list(include_str!("pricing/list.txt")));

/// The prices of `model` at `upstream` (an upstream's id) and the version of
/// their table: the config's `own` table comes before the list built in. The
/// list has no say at Bedrock and at Vertex AI, where AWS and Google set the
/// prices.
pub fn find<'a>(
    own: Option<&'a Pricing>,
    provider: Provider,
    upstream: Option<&str>,
    model: &str,
) -> Option<(&'a PriceEntry, &'a str)> {
    let others = matches!(provider, Provider::Bedrock | Provider::Vertex);
    let list = LIST.as_ref().filter(|_| !others);
    [own, list].into_iter().flatten().find_map(|table| {
        let entry = table.entry(model, upstream)?;
        Some((entry, &*table.version))
    })
}

/// How much of a request's cost the table covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostStatus {
    /// Every billed token was priced.
    Complete,
    /// Not exact: tokens without a price, unreported cache lifetimes, per-use
    /// tools or service tiers outside the table, or usage that ended early.
    Partial,
    /// No price for the model, no usage, or an overflow.
    Unknown,
}

impl CostStatus {
    /// Its name in usage records and telemetry.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Unknown => "unknown",
        }
    }
}

/// A request's cost and how much of it the table covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cost {
    /// `None` when unknown.
    pub pico: Option<Pico>,
    /// How much of the cost `pico` covers.
    pub status: CostStatus,
}

impl Cost {
    /// Nothing is known about it.
    pub const UNKNOWN: Self = Self {
        pico: None,
        status: CostStatus::Unknown,
    };
}

impl Pricing {
    /// The entry that prices `model` served by `upstream`: one scoped to the
    /// upstream before any unscoped one; within each, the first match. A
    /// model's name stands for its dated snapshots too.
    fn entry(&self, model: &str, upstream: Option<&str>) -> Option<&PriceEntry> {
        let undated = undated(model);
        let mut unscoped = None;
        for e in self.entries.iter().filter(|e| {
            let prices = |p: &ModelPattern| p.matches(model) || p.matches(undated);
            e.models.iter().any(prices)
        }) {
            if e.upstreams.is_empty() {
                unscoped = unscoped.or(Some(e));
            } else if upstream.is_some_and(|u| e.upstreams.iter().any(|id| &**id == u)) {
                return Some(e);
            }
        }
        unscoped
    }
}

/// `model` without the date that ends a snapshot's name:
/// `claude-haiku-4-5-20251001`, `claude-haiku-4-5@20251001`,
/// `gpt-5.5-2026-04-23`.
fn undated(model: &str) -> &str {
    let without = |shape: &str| {
        let (name, date) = model.split_at_checked(model.len().checked_sub(shape.len())?)?;
        let fits = |(a, b): (u8, u8)| a == b || (b == b'0' && a.is_ascii_digit());
        date.bytes().zip(shape.bytes()).all(fits).then_some(name)
    };
    ["-00000000", "@00000000", "-0000-00-00"]
        .into_iter()
        .find_map(without)
        .unwrap_or(model)
}

impl PriceEntry {
    /// The cost of a response that reported `usage`; `usage_complete` is
    /// false when the stream ended before its final usage.
    pub fn cost(&self, usage: &Usage, usage_complete: bool) -> Cost {
        let (Some(input), Some(output)) = (usage.input_tokens, usage.output_tokens) else {
            return Cost::UNKNOWN;
        };
        let read = usage.cache_read_input_tokens.unwrap_or(0);
        let written = usage.cache_creation_input_tokens.unwrap_or(0);
        let prompt = input.saturating_add(read).saturating_add(written);
        let prices = self.prices_for(prompt);

        let short = usage.cache_creation_short_tokens.unwrap_or(0);
        let long = usage.cache_creation_long_tokens.unwrap_or(0);
        // Cache writes of unknown lifetime (no split, or a total the split
        // does not cover): priced at the longer one's rate below, so the cost
        // does not undercount, and not exact.
        let unsplit = written.saturating_sub(short.saturating_add(long));
        let mut complete = usage_complete && !usage.unpriced && unsplit == 0;
        let mut total: Option<Pico> = Some(0);
        let mut add = |tokens: u64, price: Option<Pico>| {
            if tokens == 0 {
                return;
            }
            match price {
                Some(price) => {
                    total = total
                        .and_then(|t| tokens.checked_mul(price).and_then(|c| t.checked_add(c)));
                }
                None => complete = false,
            }
        };
        add(input, Some(prices.input));
        add(output, Some(prices.output));
        add(read, prices.cache_read);
        add(short, prices.cache_write);
        add(long, prices.cache_write_long);
        add(unsplit, prices.cache_write_long.or(prices.cache_write));
        match total {
            None => Cost::UNKNOWN,
            Some(pico) => Cost {
                pico: Some(pico),
                status: if complete {
                    CostStatus::Complete
                } else {
                    CostStatus::Partial
                },
            },
        }
    }

    /// The base prices with the highest tier the prompt reaches applied.
    fn prices_for(&self, prompt: u64) -> Prices {
        let mut p = self.prices;
        if let Some(tier) = self
            .tiers
            .iter()
            .rev()
            .find(|t| prompt > t.above_prompt_tokens)
        {
            p.input = tier.input.unwrap_or(p.input);
            p.output = tier.output.unwrap_or(p.output);
            p.cache_read = tier.cache_read.or(p.cache_read);
            p.cache_write = tier.cache_write.or(p.cache_write);
            p.cache_write_long = tier.cache_write_long.or(p.cache_write_long);
        }
        p
    }
}

/// Reads `pricing/list.txt`, whose head explains it; `None` if a line isn't
/// as it says.
fn read_list(text: &str) -> Option<Pricing> {
    let mut lines = text
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let version = lines.next()?.into();
    let mut entries: Vec<PriceEntry> = Vec::new();
    for line in lines {
        let mut words = line.split_whitespace();
        let name = words.next()?;
        let above = match name {
            ">" => Some(words.next()?.parse().ok()?),
            _ => None,
        };
        let mut price = || match words.next()? {
            "-" => Some(None),
            text => parse_price(text).map(Some),
        };
        let input = price()?;
        let output = price()?;
        let cache_read = price()?;
        let cache_write = price()?;
        let cache_write_long = price()?;
        match above {
            Some(above_prompt_tokens) => {
                entries.last_mut()?.tiers = Box::new([Tier {
                    above_prompt_tokens,
                    input,
                    output,
                    cache_read,
                    cache_write,
                    cache_write_long,
                }]);
            }
            None => entries.push(PriceEntry {
                models: Box::new([ModelPattern::parse(name)?]),
                upstreams: Box::new([]),
                prices: Prices {
                    input: input?,
                    output: output?,
                    cache_read,
                    cache_write,
                    cache_write_long,
                },
                tiers: Box::new([]),
            }),
        }
    }
    Some(Pricing {
        version,
        entries: entries.into(),
    })
}

/// The version of a price table that names none: 16 hex digits of a hash
/// of its parsed entries, in order. Every replica and every run of one
/// table computes the same, and a comment or a reformatted line leaves it,
/// while any price, model, upstream, or tier changes it.
pub(crate) fn content_version(entries: &[PriceEntry]) -> String {
    let mut bytes = Vec::new();
    // Length-prefixed, and an absent price tagged apart from any value, so
    // two different tables cannot encode alike.
    let text = |bytes: &mut Vec<u8>, text: &str| {
        bytes.extend_from_slice(&(text.len() as u64).to_le_bytes());
        bytes.extend_from_slice(text.as_bytes());
    };
    let price = |bytes: &mut Vec<u8>, price: Option<Pico>| match price {
        Some(p) => {
            bytes.push(1);
            bytes.extend_from_slice(&p.to_le_bytes());
        }
        None => bytes.push(0),
    };
    for entry in entries {
        bytes.extend_from_slice(&(entry.models.len() as u64).to_le_bytes());
        for model in &entry.models {
            text(&mut bytes, &model.to_string());
        }
        bytes.extend_from_slice(&(entry.upstreams.len() as u64).to_le_bytes());
        for upstream in &entry.upstreams {
            text(&mut bytes, upstream);
        }
        let p = entry.prices;
        for value in [
            Some(p.input),
            Some(p.output),
            p.cache_read,
            p.cache_write,
            p.cache_write_long,
        ] {
            price(&mut bytes, value);
        }
        bytes.extend_from_slice(&(entry.tiers.len() as u64).to_le_bytes());
        for t in &entry.tiers {
            bytes.extend_from_slice(&t.above_prompt_tokens.to_le_bytes());
            for value in [
                t.input,
                t.output,
                t.cache_read,
                t.cache_write,
                t.cache_write_long,
            ] {
                price(&mut bytes, value);
            }
        }
    }
    format!("{:016x}", xxhash_rust::xxh3::xxh3_64(&bytes))
}

/// Pico-USD in one USD: costs are integers in this unit.
pub const PICO_PER_USD: u64 = 1_000_000_000_000;

/// Parses USD per million tokens (`"4.00"`) into pico-USD per token: the
/// value times 10^6, exact for at most six decimals.
pub(crate) fn parse_price(text: &str) -> Option<Pico> {
    parse_fixed(text, 6)
}

/// Parses a cost written by [`Usd`] (a decimal with at most 12 decimals)
/// back into pico-USD; `None` for anything else or an overflow.
pub fn parse_usd(text: &str) -> Option<Pico> {
    parse_fixed(text, 12)
}

/// A non-negative decimal with at most `decimals` decimals, times
/// 10^`decimals`, exact; `None` for anything else or an overflow.
fn parse_fixed(text: &str, decimals: usize) -> Option<u64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || (text.contains('.') && !digits(fraction)) || fraction.len() > decimals {
        return None;
    }
    let whole: u64 = whole.parse().ok()?;
    // At most `decimals` digits, padded to that many: no overflow for 12.
    let mut scale = 1u64;
    let scaled = fraction
        .bytes()
        .chain(std::iter::repeat(b'0'))
        .take(decimals)
        .fold(0u64, |acc, b| {
            scale *= 10;
            acc * 10 + u64::from(b - b'0')
        });
    whole.checked_mul(scale)?.checked_add(scaled)
}

/// A cost in USD as a decimal string, exact: pico-USD with trailing zeros
/// trimmed (`1_234_500_000` → `"0.0012345"`).
pub struct Usd(pub Pico);

impl fmt::Display for Usd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (whole, mut fraction) = (self.0 / PICO_PER_USD, self.0 % PICO_PER_USD);
        write!(f, "{whole}")?;
        if fraction > 0 {
            // Trim trailing zeros arithmetically: no intermediate string.
            let mut width = 12;
            while fraction % 10 == 0 {
                fraction /= 10;
                width -= 1;
            }
            write!(f, ".{fraction:0width$}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
