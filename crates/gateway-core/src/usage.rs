//! Token usage extraction from responses: Anthropic Messages streams in
//! `messages`, OpenAI Responses streams in `responses`, Chat Completions
//! streams in `chat`, and non-streaming JSON bodies of all APIs in `json`;
//! [`UsageScanner`] picks one per API and content type. HTTP chunk boundaries
//! are not SSE boundaries: the stream scanners take lines split anywhere,
//! including inside UTF-8.

mod anthropic;
mod chat;
mod fields;
mod json;
mod messages;
mod openai;
mod output;
mod responses;

pub use chat::ChatUsageScanner;
pub use json::JsonUsageScanner;
pub use messages::MessagesUsageScanner;
pub use responses::ResponsesUsageScanner;

use crate::api::Api;

/// Longest usage-bearing data line kept. Larger events mark usage unknown
/// instead of growing memory.
pub(crate) const MAX_USAGE_LINE_BYTES: usize = 64 * 1024;
/// Bytes kept from lines of other events: enough to recognize `event:` lines.
const CLASSIFY_PREFIX_BYTES: usize = 32;
/// Longest data line of a content block read. A `tool_use` start carries an
/// empty `input`, and a delta is a few words, so longer lines are other block
/// types and signatures, which are skipped.
const MAX_BLOCK_LINE_BYTES: usize = 4 * 1024;
/// Distinct tool names counted per response; further ones count as overflow.
pub(crate) const MAX_TOOL_NAMES: usize = 8;
/// Longest tool name counted by name.
pub(crate) const MAX_TOOL_NAME_BYTES: usize = 64;
/// Longest model name kept from a response. Every record, OTLP batch, and
/// metric series carries it, so a longer one is dropped.
pub(crate) const MAX_RECORDED_MODEL_BYTES: usize = 128;

/// Records `model` when it fits [`MAX_RECORDED_MODEL_BYTES`], allocating
/// only when it differs from the model already recorded: streams repeat it.
fn record_model(slot: &mut Option<Box<str>>, model: Option<&str>) {
    if let Some(model) = model.filter(|m| m.len() <= MAX_RECORDED_MODEL_BYTES)
        && slot.as_deref() != Some(model)
    {
        *slot = Some(model.into());
    }
}

/// Whether an OpenAI `service_tier` is billed outside the token prices:
/// any tier but `default` makes the cost partial.
fn unpriced_tier(tier: Option<&str>) -> bool {
    tier.is_some_and(|tier| tier != "default")
}

/// Token counts reported by the provider, in Anthropic's meaning: input
/// tokens exclude cache reads and writes. `None` when the response did not
/// report the field.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// Uncached input tokens.
    pub input_tokens: Option<u64>,
    /// Output tokens, reasoning included.
    pub output_tokens: Option<u64>,
    /// Input tokens written to the prompt cache.
    pub cache_creation_input_tokens: Option<u64>,
    /// Input tokens read from the prompt cache.
    pub cache_read_input_tokens: Option<u64>,
    /// Cache writes for the provider's shorter lifetime, 5 minutes at
    /// Anthropic and 30 at OpenAI, when reported.
    pub cache_creation_short_tokens: Option<u64>,
    /// Cache writes for the longer one, an hour at Anthropic and 12 at
    /// OpenAI, when reported.
    pub cache_creation_long_tokens: Option<u64>,
    /// The response used something that token prices or these counts leave
    /// out: per-use server tools (`server_tool_use`) or OpenAI's hosted
    /// tools, a service tier or speed other than standard, US-only inference,
    /// or model calls that only `usage.iterations` reports.
    pub unpriced: bool,
}

/// How much of the usage a scan saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageStatus {
    /// The provider's final usage report arrived (Messages `message_delta`,
    /// a Responses terminal event, a Chat usage chunk, a JSON body's `usage`).
    Complete,
    /// A Messages stream ended after `message_start`: output tokens are a lower
    /// bound.
    Partial,
    /// No usable usage event, or a usage event was malformed or oversized.
    Unknown,
}

impl UsageStatus {
    /// Its name in usage records and telemetry.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Unknown => "unknown",
        }
    }
}

/// `tool_use` blocks of one response, by tool name. Fixed size, so counting
/// never allocates after the first tool call boxes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCalls {
    names: [([u8; MAX_TOOL_NAME_BYTES], u8, u32); MAX_TOOL_NAMES],
    len: usize,
    /// Calls whose name was too long, not a plain token, or beyond
    /// [`MAX_TOOL_NAMES`] distinct names.
    other: u32,
}

impl ToolCalls {
    fn new() -> Self {
        Self {
            names: [([0; MAX_TOOL_NAME_BYTES], 0, 0); MAX_TOOL_NAMES],
            len: 0,
            other: 0,
        }
    }

    fn count(&mut self, name: &str) {
        if crate::agent::label(name.as_bytes()).is_none() || name.len() > MAX_TOOL_NAME_BYTES {
            self.other = self.other.saturating_add(1);
            return;
        }
        let used = self.names.get_mut(..self.len).unwrap_or_default();
        if let Some(entry) = used
            .iter_mut()
            .find(|(bytes, len, _)| bytes.get(..usize::from(*len)) == Some(name.as_bytes()))
        {
            entry.2 = entry.2.saturating_add(1);
        } else if let Some(entry) = self.names.get_mut(self.len) {
            if let Some(dst) = entry.0.get_mut(..name.len()) {
                dst.copy_from_slice(name.as_bytes());
            }
            // The length check above bounds it to 64.
            entry.1 = name.len() as u8;
            entry.2 = 1;
            self.len += 1;
        } else {
            self.other = self.other.saturating_add(1);
        }
    }

    /// Tool names and call counts, in first-call order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, u32)> {
        self.names
            .get(..self.len)
            .unwrap_or_default()
            .iter()
            .filter_map(|(bytes, len, count)| {
                let name = std::str::from_utf8(bytes.get(..usize::from(*len))?).ok()?;
                Some((name, *count))
            })
    }

    /// Calls not counted by name.
    pub fn other(&self) -> u32 {
        self.other
    }
}

/// Counts a call of the tool `name`, boxing the table on the first.
fn count_tool(tools: &mut Option<Box<ToolCalls>>, name: &str) {
    tools
        .get_or_insert_with(|| Box::new(ToolCalls::new()))
        .count(name);
}

/// The usage scanner for one response body: an SSE stream of any of the APIs,
/// a non-streaming JSON body, or neither. An enum, so the per-chunk call is a
/// match, not a virtual call; the other scanners are boxed, so Messages
/// streams keep their size.
#[derive(Debug)]
pub enum UsageScanner {
    /// An Anthropic Messages stream.
    Messages(MessagesUsageScanner),
    /// An OpenAI Responses stream.
    Responses(Box<ResponsesUsageScanner>),
    /// An OpenAI Chat Completions stream, or one of the older Completions.
    Chat(Box<ChatUsageScanner>),
    /// A non-streaming JSON body of any of the APIs.
    Json(Box<JsonUsageScanner>),
    /// Something that can't say what it took, such as a sound. Not read.
    Mute,
}

impl UsageScanner {
    /// For an SSE stream of `api`.
    pub fn new(api: Api) -> Self {
        match api {
            Api::Messages => Self::Messages(MessagesUsageScanner::new()),
            Api::Responses => Self::Responses(Box::default()),
            Api::ChatCompletions | Api::Completions => Self::Chat(Box::default()),
        }
    }

    /// For a non-streaming JSON body of `api`.
    pub fn json(api: Api) -> Self {
        Self::Json(Box::new(JsonUsageScanner::new(api)))
    }

    /// Feeds the next chunk of response bytes.
    pub fn feed(&mut self, chunk: &[u8]) {
        match self {
            Self::Messages(s) => s.feed(chunk),
            Self::Responses(s) => s.feed(chunk),
            Self::Chat(s) => s.feed(chunk),
            Self::Json(s) => s.feed(chunk),
            Self::Mute => {}
        }
    }

    /// Whether a stream has brought any of the model's own words so far: text,
    /// thinking or a tool call.
    pub fn has_output(&self) -> bool {
        match self {
            Self::Messages(s) => s.has_output(),
            Self::Responses(s) => s.has_output(),
            Self::Chat(s) => s.has_output(),
            Self::Json(_) | Self::Mute => false,
        }
    }

    /// What the scan saw, once the body has ended.
    pub fn finish(self) -> Scanned {
        match self {
            Self::Messages(s) => s.finish(),
            Self::Responses(s) => s.finish(),
            Self::Chat(s) => s.finish(),
            Self::Json(s) => s.finish(),
            Self::Mute => Scanned {
                model: None,
                usage: Usage::default(),
                status: UsageStatus::Unknown,
                tool_calls: None,
            },
        }
    }
}

/// What a response's usage scan saw, taken when its body ends.
#[derive(Debug)]
pub struct Scanned {
    /// The model the provider reported serving.
    pub model: Option<Box<str>>,
    /// The counts the response reported.
    pub usage: Usage,
    /// How much of the usage the scan saw.
    pub status: UsageStatus,
    /// The tool calls the response started.
    pub tool_calls: Option<Box<ToolCalls>>,
}

/// Cuts a stream's chunks into lines, carrying a partial line to the next
/// chunk.
#[derive(Debug, Default)]
struct Lines {
    /// Partial line carried over from the previous chunk.
    line: Vec<u8>,
    /// The carried line was longer than the bytes kept.
    truncated: bool,
}

impl Lines {
    /// Calls `process` on each line that ends in `chunk`, with whether it was
    /// truncated; a partial line keeps at most `limit` bytes. Takes the
    /// scanner apart from its `Lines`, so `process` can borrow it mutably.
    #[inline(always)]
    fn feed<S>(
        &mut self,
        mut chunk: &[u8],
        scanner: &mut S,
        limit: impl Fn(&S) -> usize,
        mut process: impl FnMut(&mut S, &[u8], bool),
    ) {
        // SIMD search: every streamed byte passes through here.
        while let Some(newline) = memchr::memchr(b'\n', chunk) {
            let (segment, rest) = chunk.split_at(newline);
            chunk = rest.get(1..).unwrap_or_default();
            if self.line.is_empty() && !self.truncated {
                // Common case: the whole line is in this chunk; no copy.
                process(scanner, segment, false);
            } else {
                self.carry(segment, limit(scanner));
                process(scanner, &self.line, self.truncated);
                // Keeps the allocation for the next carried line.
                self.line.clear();
                self.truncated = false;
            }
        }
        if !chunk.is_empty() {
            self.carry(chunk, limit(scanner));
        }
    }

    fn carry(&mut self, bytes: &[u8], limit: usize) {
        let room = limit.saturating_sub(self.line.len());
        if bytes.len() > room {
            self.truncated = true;
        }
        self.line
            .extend_from_slice(bytes.get(..room.min(bytes.len())).unwrap_or_default());
    }
}

#[cfg(test)]
mod tests;
