//! The usage-bearing shapes as OpenAI writes them, for the Responses and
//! Chat Completions scanners, and the tool calls a Responses item stands for.

use serde::Deserialize;

use super::Usage;

/// `usage`, as OpenAI's Responses API reports it.
#[derive(Deserialize)]
pub(super) struct OpenAiUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    input_tokens_details: Option<InputDetails>,
}

#[derive(Deserialize, Default)]
struct InputDetails {
    cached_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    cache_write_tokens_details: Option<CacheWrites>,
}

/// `cache_write_tokens` by lifetime, which only Responses reports.
#[derive(Deserialize)]
struct CacheWrites {
    ttl_30m_tokens: Option<u64>,
    ttl_12h_tokens: Option<u64>,
}

impl OpenAiUsage {
    pub(super) fn merge_into(self, usage: &mut Usage) {
        merge_openai(
            usage,
            self.input_tokens,
            self.output_tokens,
            self.input_tokens_details,
        );
    }
}

/// Into Wye's meaning: OpenAI's input count includes the tokens read from
/// the cache and written to it, ours neither.
fn merge_openai(
    usage: &mut Usage,
    input: Option<u64>,
    output: Option<u64>,
    details: Option<InputDetails>,
) {
    let details = details.unwrap_or_default();
    let read = details.cached_tokens.unwrap_or(0);
    let written = details.cache_write_tokens;
    let cached = read.saturating_add(written.unwrap_or(0));
    usage.input_tokens = input.map(|i| i.saturating_sub(cached));
    usage.cache_read_input_tokens = input.map(|_| read);
    usage.cache_creation_input_tokens = written;
    if let Some(split) = details.cache_write_tokens_details {
        usage.cache_creation_short_tokens = split.ttl_30m_tokens;
        usage.cache_creation_long_tokens = split.ttl_12h_tokens;
    }
    usage.output_tokens = output;
}

/// `usage`, as Chat Completions reports it, and Embeddings.
#[derive(Deserialize)]
pub(super) struct ChatUsage {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    total_tokens: Option<u64>,
    prompt_tokens_details: Option<InputDetails>,
}

impl ChatUsage {
    /// Reasoning tokens are part of `completion_tokens`, as billed. An
    /// embedding has no such field, since its total is the prompt's.
    pub(super) fn merge_into(self, usage: &mut Usage) {
        let written = || self.total_tokens?.checked_sub(self.prompt_tokens?);
        let output = self.completion_tokens.or_else(written);
        merge_openai(
            usage,
            self.prompt_tokens,
            output,
            self.prompt_tokens_details,
        );
        // Chat Completions writes for 30 minutes only, and reports no split.
        usage.cache_creation_short_tokens = usage.cache_creation_input_tokens;
    }
}

/// The start of a Responses output item (`response.output_item.added`): an
/// item starts without its content.
#[derive(Deserialize)]
pub(super) struct OutputItem<'a> {
    #[serde(rename = "type")]
    pub(super) kind: &'a str,
    pub(super) name: Option<&'a str>,
}

/// Hosted tools OpenAI bills per call, outside token prices.
const HOSTED_TOOLS: [&str; 4] = [
    "web_search",
    "file_search",
    "code_interpreter",
    "image_generation",
];

/// The tool call a Responses output item of type `kind` stands for: the
/// name counted, and whether it is a hosted tool billed per call. `None`
/// for messages, reasoning, and anything else that is not a call.
pub(super) fn openai_tool<'a>(kind: &'a str, name: Option<&'a str>) -> Option<(&'a str, bool)> {
    match kind {
        "function_call" | "custom_tool_call" => Some((name.unwrap_or_default(), false)),
        kind => {
            let tool = kind.strip_suffix("_call")?;
            Some((tool, HOSTED_TOOLS.contains(&tool)))
        }
    }
}
