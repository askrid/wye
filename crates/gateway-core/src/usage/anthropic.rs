//! The usage-bearing events as Anthropic writes them, deserialized with
//! borrowed strings: no allocation unless a value has escapes.

use std::{borrow::Cow, fmt, ops::Deref};

use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, SeqAccess, Visitor},
};

use super::{Usage, output::Output};

/// A string borrowed from the event, owned only when it has escapes. serde
/// borrows a `Cow` field, but not one inside an `Option`, so an optional
/// string is an `Option<Text>`.
#[derive(Deserialize)]
#[serde(transparent)]
pub(super) struct Text<'a>(#[serde(borrow)] Cow<'a, str>);

impl Deref for Text<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

#[derive(Deserialize)]
pub(super) struct StartData<'a> {
    #[serde(borrow)]
    pub(super) message: StartMessage<'a>,
}

#[derive(Deserialize)]
pub(super) struct StartMessage<'a> {
    #[serde(borrow)]
    pub(super) model: Option<Text<'a>>,
    #[serde(borrow)]
    pub(super) usage: Option<RawUsage<'a>>,
}

#[derive(Deserialize)]
pub(super) struct BlockStartData<'a> {
    #[serde(borrow)]
    pub(super) content_block: ContentBlock<'a>,
}

#[derive(Deserialize)]
pub(super) struct ContentBlock<'a> {
    #[serde(rename = "type")]
    pub(super) kind: &'a str,
    pub(super) name: Option<&'a str>,
}

#[derive(Deserialize)]
pub(super) struct BlockDeltaData {
    pub(super) delta: Option<Output>,
}

#[derive(Deserialize)]
pub(super) struct DeltaData<'a> {
    #[serde(borrow)]
    pub(super) usage: Option<RawUsage<'a>>,
}

#[derive(Deserialize)]
pub(super) struct RawUsage<'a> {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation: Option<RawCacheCreation>,
    server_tool_use: Option<AnyCount>,
    #[serde(borrow)]
    service_tier: Option<Text<'a>>,
    #[serde(borrow)]
    speed: Option<Text<'a>>,
    #[serde(borrow)]
    inference_geo: Option<Text<'a>>,
    #[serde(borrow)]
    iterations: Option<Iterations<'a>>,
}

/// `usage.iterations`, the model calls behind an answer. The counts beside it
/// leave some of them out.
#[derive(Default)]
struct Iterations<'a> {
    /// There was a call besides the ordinary ones: a compaction, the advisor,
    /// or another model after a refusal.
    others: bool,
    /// The model that answered after a refusal.
    fallback: Option<Text<'a>>,
}

#[derive(Deserialize)]
struct Iteration<'a> {
    #[serde(rename = "type", borrow)]
    kind: Option<Text<'a>>,
    #[serde(borrow)]
    model: Option<Text<'a>>,
}

impl<'de: 'a, 'a> Deserialize<'de> for Iterations<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_seq(IterationsVisitor)
    }
}

/// Reads the list without keeping it: every answer has one.
struct IterationsVisitor;

impl<'de> Visitor<'de> for IterationsVisitor {
    type Value = Iterations<'de>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of model calls")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut seen = Iterations::default();
        while let Some(call) = seq.next_element::<Iteration<'de>>()? {
            match call.kind.as_deref() {
                None | Some("message") => continue,
                Some("fallback_message") => seen.fallback = call.model,
                Some(_) => {}
            }
            seen.others = true;
        }
        Ok(seen)
    }
}

#[derive(Deserialize)]
struct RawCacheCreation {
    ephemeral_5m_input_tokens: Option<u64>,
    ephemeral_1h_input_tokens: Option<u64>,
}

/// Whether any value in an object is a positive count; other values are
/// skipped, so a new field cannot fail the usage read. Allocates nothing.
struct AnyCount(bool);

impl<'de> Deserialize<'de> for AnyCount {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(AnyCountVisitor)
    }
}

struct AnyCountVisitor;

impl<'de> Visitor<'de> for AnyCountVisitor {
    type Value = AnyCount;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a count or an object of counts")
    }

    fn visit_u64<E>(self, n: u64) -> Result<AnyCount, E> {
        Ok(AnyCount(n > 0))
    }

    fn visit_i64<E>(self, n: i64) -> Result<AnyCount, E> {
        Ok(AnyCount(n > 0))
    }

    fn visit_f64<E>(self, _: f64) -> Result<AnyCount, E> {
        Ok(AnyCount(false))
    }

    fn visit_str<E>(self, _: &str) -> Result<AnyCount, E> {
        Ok(AnyCount(false))
    }

    fn visit_bool<E>(self, _: bool) -> Result<AnyCount, E> {
        Ok(AnyCount(false))
    }

    fn visit_unit<E>(self) -> Result<AnyCount, E> {
        Ok(AnyCount(false))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<AnyCount, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(AnyCount(false))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<AnyCount, A::Error> {
        let mut any = false;
        while let Some((_, AnyCount(n))) = map.next_entry::<IgnoredAny, AnyCount>()? {
            any |= n;
        }
        Ok(AnyCount(any))
    }
}

impl RawUsage<'_> {
    /// The model that answered after another had refused partway through a
    /// stream, whose first event names the one that refused.
    pub(super) fn fallback_model(&self) -> Option<&str> {
        self.iterations.as_ref()?.fallback.as_deref()
    }

    /// Later events replace earlier counts; `message_delta` output tokens are
    /// cumulative.
    pub(super) fn merge_into(self, usage: &mut Usage) {
        let take = |field: &mut Option<u64>, value: Option<u64>| *field = value.or(*field);
        take(&mut usage.input_tokens, self.input_tokens);
        take(&mut usage.output_tokens, self.output_tokens);
        take(
            &mut usage.cache_creation_input_tokens,
            self.cache_creation_input_tokens,
        );
        take(
            &mut usage.cache_read_input_tokens,
            self.cache_read_input_tokens,
        );
        if let Some(split) = self.cache_creation {
            take(
                &mut usage.cache_creation_short_tokens,
                split.ephemeral_5m_input_tokens,
            );
            take(
                &mut usage.cache_creation_long_tokens,
                split.ephemeral_1h_input_tokens,
            );
        }
        let non_standard = |v: &Option<Text<'_>>| v.as_deref().is_some_and(|v| v != "standard");
        usage.unpriced |= self.server_tool_use.is_some_and(|tools| tools.0)
            || non_standard(&self.service_tier)
            || non_standard(&self.speed)
            || self.inference_geo.as_deref() == Some("us")
            || self.iterations.is_some_and(|calls| calls.others);
    }
}
