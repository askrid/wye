//! The usage scanner for Anthropic Messages streams. It reads the forwarded
//! bytes without changing, delaying, or copying them: it keeps at most one
//! partial line, parses JSON only for the two events that carry usage
//! (`message_start` and `message_delta`), for `content_block_start` (once
//! per content block, to count `tool_use` blocks by tool name), and for
//! `content_block_delta` until one brings output. It skips every other event
//! after reading its line prefix.

use super::{
    CLASSIFY_PREFIX_BYTES, Lines, MAX_BLOCK_LINE_BYTES, MAX_USAGE_LINE_BYTES, Scanned, ToolCalls,
    Usage, UsageStatus,
    anthropic::{BlockDeltaData, BlockStartData, DeltaData, StartData},
    count_tool, record_model,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Event {
    #[default]
    Other,
    MessageStart,
    MessageDelta,
    ContentBlockStart,
    /// Only until there is output.
    ContentBlockDelta,
}

/// Incremental usage scanner for one Anthropic Messages stream.
#[derive(Debug, Default)]
pub struct MessagesUsageScanner {
    pub(super) lines: Lines,
    event: Event,
    usage: Usage,
    model: Option<Box<str>>,
    /// Boxed on the first `tool_use` block: responses without tool calls
    /// stay small.
    pub(super) tools: Option<Box<ToolCalls>>,
    saw_start: bool,
    saw_delta: bool,
    has_output: bool,
    /// A usage event could not be read; the counts are not trustworthy.
    corrupt: bool,
}

impl MessagesUsageScanner {
    /// For a stream that has not started.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the next chunk of the stream, split anywhere.
    pub fn feed(&mut self, chunk: &[u8]) {
        let mut lines = std::mem::take(&mut self.lines);
        lines.feed(chunk, self, Self::line_limit, Self::process_line);
        self.lines = lines;
    }

    /// Bytes kept of a partial line: as much as the current event needs.
    fn line_limit(&self) -> usize {
        match self.event {
            Event::Other => CLASSIFY_PREFIX_BYTES,
            Event::MessageStart | Event::MessageDelta => MAX_USAGE_LINE_BYTES,
            Event::ContentBlockStart | Event::ContentBlockDelta => MAX_BLOCK_LINE_BYTES,
        }
    }

    fn process_line(&mut self, line: &[u8], truncated: bool) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            self.event = Event::Other;
        } else if let Some(name) = line.strip_prefix(b"event:") {
            self.event = match name.trim_ascii() {
                b"message_start" => Event::MessageStart,
                b"message_delta" => Event::MessageDelta,
                b"content_block_start" => Event::ContentBlockStart,
                b"content_block_delta" if !self.has_output => Event::ContentBlockDelta,
                _ => Event::Other,
            };
        } else if let Some(data) = line.strip_prefix(b"data:") {
            if self.event == Event::Other {
                return;
            }
            if truncated {
                // Only these two carry usage. An oversized block start is not a
                // tool call.
                self.corrupt |= matches!(self.event, Event::MessageStart | Event::MessageDelta);
                return;
            }
            self.read_data(data.trim_ascii());
        }
    }

    fn read_data(&mut self, data: &[u8]) {
        match self.event {
            Event::MessageStart => match serde_json::from_slice::<StartData>(data) {
                Ok(start) => {
                    self.saw_start = true;
                    record_model(&mut self.model, start.message.model.as_deref());
                    if let Some(raw) = start.message.usage {
                        raw.merge_into(&mut self.usage);
                    }
                }
                Err(_) => self.corrupt = true,
            },
            Event::MessageDelta => match serde_json::from_slice::<DeltaData>(data) {
                Ok(delta) => {
                    if let Some(raw) = delta.usage {
                        self.saw_delta = true;
                        record_model(&mut self.model, raw.fallback_model());
                        raw.merge_into(&mut self.usage);
                    }
                }
                Err(_) => self.corrupt = true,
            },
            // Borrowed parse: no allocation. A name with escapes fails to
            // borrow and is skipped, like any malformed block start.
            Event::ContentBlockStart => {
                let Ok(start) = serde_json::from_slice::<BlockStartData<'_>>(data) else {
                    return;
                };
                let block = start.content_block;
                // Only the call of a tool has a name.
                self.has_output |= block.name.is_some();
                if block.kind == "tool_use" {
                    count_tool(&mut self.tools, block.name.unwrap_or_default());
                }
            }
            // One that can't be read isn't known to be empty. To go on looking
            // would cost time with every event of such a stream.
            Event::ContentBlockDelta => {
                let block = serde_json::from_slice::<BlockDeltaData>(data).ok();
                let output = block.and_then(|block| block.delta);
                self.has_output |= output.is_none_or(|output| output.0);
            }
            Event::Other => {}
        }
    }

    /// The counts reported so far.
    pub fn usage(&self) -> Usage {
        self.usage
    }

    /// Model the provider reported in `message_start`.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// How much of the usage the stream has reported.
    pub fn status(&self) -> UsageStatus {
        match (self.corrupt, self.saw_start, self.saw_delta) {
            (true, _, _) | (false, false, false) => UsageStatus::Unknown,
            (false, _, true) => UsageStatus::Complete,
            (false, true, false) => UsageStatus::Partial,
        }
    }

    /// Whether the model has said anything yet.
    pub fn has_output(&self) -> bool {
        self.has_output
    }

    /// What the scan saw, once the stream has ended.
    pub fn finish(self) -> Scanned {
        Scanned {
            status: self.status(),
            usage: self.usage,
            model: self.model,
            tool_calls: self.tools,
        }
    }
}
