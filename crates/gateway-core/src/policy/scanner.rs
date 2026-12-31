//! The structure scanner behind [`PolicyScanner`].

use super::{MAX_MODEL_BYTES, PolicyError};
use crate::api::Api;
use crate::json::{Kept, Nesting, StringEnd, is_space, short_string_len};

/// What the bytes of the current top-level string are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Capture {
    None,
    /// A top-level key, kept to compare with `model` and the output-token
    /// fields.
    Key,
    /// The value of `model`.
    Model,
}

/// Bytes kept of a top-level key: enough to compare with the longest
/// output-token field, `max_completion_tokens`.
const KEY_CAP: usize = 24;

/// Incremental reader of one request body's top-level `model` and
/// output-token field.
pub struct PolicyScanner {
    error: Option<PolicyError>,
    started: bool,
    nest: Nesting,
    in_string: bool,
    string: StringEnd,
    expect_key: bool,
    capture: Capture,
    key: Kept<KEY_CAP>,
    /// The API's output-token fields.
    output_token_fields: &'static [&'static str],
    /// The string has an escape, or (a key) a non-ASCII byte: it may read
    /// as another key once decoded or case-folded.
    escaped: bool,
    /// Offset in the body of the last top-level key, up to `model`.
    key_start: u64,
    /// The last top-level key was `model` and its value comes next.
    model_next: bool,
    model: Kept<MAX_MODEL_BYTES>,
    /// Offset of the model value's first byte in the body.
    model_start: u64,
    found: bool,
    /// Body bytes fed before the current chunk.
    offset: u64,
    /// The last top-level key was an output-token field and its value comes
    /// next.
    output_tokens_next: bool,
    /// Digits of the output-token field are being read.
    output_tokens_reading: bool,
    output_tokens_value: u64,
    output_tokens_seen: bool,
    /// The output-token field, once its value has been read completely.
    output_tokens: Option<u64>,
    /// Somebody wants to know `stream`.
    wants_stream: bool,
    /// The last top-level key was `stream` and its value comes next.
    stream_next: bool,
    /// `stream`, once its value has begun.
    stream: Option<bool>,
}

impl PolicyScanner {
    pub(crate) fn for_api(api: Api) -> Self {
        Self {
            error: None,
            started: false,
            nest: Nesting::default(),
            in_string: false,
            string: StringEnd::default(),
            expect_key: false,
            capture: Capture::None,
            key: Kept::default(),
            output_token_fields: api.output_token_fields(),
            escaped: false,
            key_start: 0,
            model_next: false,
            model: Kept::default(),
            model_start: 0,
            found: false,
            offset: 0,
            output_tokens_next: false,
            output_tokens_reading: false,
            output_tokens_value: 0,
            output_tokens_seen: false,
            output_tokens: None,
            wants_stream: false,
            stream_next: false,
            stream: None,
        }
    }

    /// Leaves the output-token field alone: without a ceiling, what it holds
    /// is between the client and the provider.
    pub(crate) fn without_token_field(mut self) -> Self {
        self.output_token_fields = &[];
        self
    }

    /// Reads `stream` too, which can stand far behind the model.
    pub(crate) fn with_stream(mut self) -> Self {
        self.wants_stream = true;
        self
    }

    /// Whether the model is known, and `stream` if somebody wants that.
    pub fn is_complete(&self) -> bool {
        self.model().is_some() && (self.stream.is_some() || !self.wants_stream)
    }

    /// Whether the request asks for a stream, as far as it has been read. A
    /// provider refuses a `stream` that is neither `true` nor `false`.
    pub fn streams(&self) -> bool {
        self.stream == Some(true)
    }

    /// The model, once its value has been read completely.
    pub fn model(&self) -> Option<&str> {
        if !self.found {
            return None;
        }
        // Built only from complete string contents without escapes; a body
        // that is not UTF-8 there yields no model.
        std::str::from_utf8(self.model.bytes()).ok()
    }

    /// Where the body has its `"model": "…"`, once read: from the key's
    /// first quote to the value's last. Lets a caller put something else there
    /// and keep every other byte.
    pub fn model_pair(&self) -> Option<std::ops::Range<u64>> {
        self.model()?;
        // The value has no escapes, so its length is that of its bytes.
        let quote = self.model_start + self.model.bytes().len() as u64;
        Some(self.key_start..quote + 1)
    }

    /// The requested output-token maximum, once its value was read completely.
    pub fn max_output_tokens(&self) -> Option<u64> {
        self.output_tokens
    }

    /// The first problem found, if any. Scanning stops there.
    pub fn error(&self) -> Option<PolicyError> {
        self.error
    }

    /// The outcome once the body has ended.
    pub fn finish(&self) -> Result<&str, PolicyError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        self.model().ok_or(if self.found {
            PolicyError::Invalid
        } else {
            PolicyError::Missing
        })
    }

    /// Reads the next chunk of the body, split anywhere.
    pub fn feed(&mut self, chunk: &[u8]) {
        let mut i = 0;
        while i < chunk.len() && self.error.is_none() {
            if self.in_string {
                let rest = chunk.get(i..).unwrap_or_default();
                let end = self.string.find(rest);
                let content = rest.get(..end.unwrap_or(rest.len())).unwrap_or_default();
                self.keep(content);
                match end {
                    Some(quote) => {
                        self.in_string = false;
                        self.end_string();
                        i += quote + 1;
                    }
                    None => i = chunk.len(),
                }
                continue;
            }
            let Some(&byte) = chunk.get(i) else { break };
            i += 1;
            if let Err(error) = self.structural(chunk, byte, &mut i) {
                self.error = Some(error);
            }
        }
        self.offset += chunk.len() as u64;
    }

    /// Handles `byte`, outside strings, with `i` just after it.
    #[inline(always)]
    fn structural(&mut self, chunk: &[u8], byte: u8, i: &mut usize) -> Result<(), PolicyError> {
        if is_space(byte) {
            if self.output_tokens_reading {
                self.end_output_tokens()?;
            }
            return Ok(());
        }
        if !self.started {
            self.started = true;
            if byte != b'{' {
                return Err(PolicyError::Malformed);
            }
        } else if self.nest.depth() == 0 {
            // A value after the object: a parser that reads only the first
            // would not see what this scanner checks in the second.
            return Err(PolicyError::Malformed);
        }
        match byte {
            b'"' => {
                if self.output_tokens_next {
                    return Err(PolicyError::InvalidOutputTokens);
                }
                let top_key = self.nest.depth() == 1 && self.expect_key;
                let model_value = self.nest.depth() == 1 && self.model_next;
                self.expect_key = false;
                self.model_next = false;
                self.stream_next = false;
                if !top_key && !model_value {
                    // Most strings: nested or ordinary values, often short.
                    let rest = chunk.get(*i..).unwrap_or_default();
                    if let Some(len) = short_string_len(rest) {
                        *i += len + 1;
                        return Ok(());
                    }
                }
                self.capture = match (top_key, model_value) {
                    (true, _) => Capture::Key,
                    (_, true) => Capture::Model,
                    _ => Capture::None,
                };
                self.key.clear();
                self.escaped = false;
                if top_key && !self.found {
                    self.key_start = self.offset + *i as u64 - 1;
                }
                if model_value {
                    self.model.clear();
                    self.model_start = self.offset + *i as u64;
                }
                self.in_string = true;
            }
            b'{' | b'[' => {
                self.check_not_model_value()?;
                if self.output_tokens_next {
                    return Err(PolicyError::InvalidOutputTokens);
                }
                self.nest.open(byte == b'[');
                self.expect_key = byte == b'{';
            }
            b'}' | b']' => {
                self.end_output_tokens()?;
                if !self.nest.closes(byte == b']') {
                    return Err(PolicyError::Malformed);
                }
                self.check_not_model_value()?;
                self.nest.close(byte == b']');
                self.expect_key = false;
            }
            b',' => {
                self.end_output_tokens()?;
                self.check_not_model_value()?;
                self.expect_key = self.nest.in_object();
            }
            b':' => {}
            // A number, `true`, `false`, or `null`. Any other byte is not
            // JSON, and a provider that reads it anyway (a NUL in UTF-16
            // text, an unquoted key, a comment) could see other keys than
            // these.
            b'0'..=b'9'
            | b'-'
            | b'+'
            | b'.'
            | b'E'
            | b'a'
            | b'e'
            | b'f'
            | b'l'
            | b'n'
            | b'r'
            | b's'
            | b't'
            | b'u' => {
                self.check_not_model_value()?;
                if self.stream_next && self.nest.depth() == 1 {
                    self.stream_next = false;
                    self.stream = Some(byte == b't');
                }
                if self.output_tokens_next || self.output_tokens_reading {
                    self.output_tokens_next = false;
                    self.output_tokens_reading = true;
                    let digit = byte.wrapping_sub(b'0');
                    self.output_tokens_value = (digit < 10)
                        .then(|| self.output_tokens_value.checked_mul(10))
                        .flatten()
                        .and_then(|v| v.checked_add(u64::from(digit)))
                        .ok_or(PolicyError::InvalidOutputTokens)?;
                }
            }
            _ => return Err(PolicyError::Malformed),
        }
        Ok(())
    }

    /// `model` takes a string; anything else where its value goes is invalid.
    #[inline(always)]
    fn check_not_model_value(&self) -> Result<(), PolicyError> {
        if self.nest.depth() == 1 && self.model_next {
            return Err(PolicyError::Invalid);
        }
        Ok(())
    }

    /// Completes a token-field value at a terminator; a key whose value
    /// never started is an error.
    fn end_output_tokens(&mut self) -> Result<(), PolicyError> {
        if self.output_tokens_reading {
            self.output_tokens_reading = false;
            self.output_tokens = Some(self.output_tokens_value);
        } else if self.output_tokens_next {
            return Err(PolicyError::InvalidOutputTokens);
        }
        Ok(())
    }

    fn keep(&mut self, content: &[u8]) {
        if self.capture == Capture::None {
            return;
        }
        // Go's encoding/json, for one, folds `\u212a` (the Kelvin sign) to `k`.
        if content.contains(&b'\\') || (self.capture == Capture::Key && !content.is_ascii()) {
            self.escaped = true;
        }
        match self.capture {
            Capture::Key => self.key.push(content),
            Capture::Model => self.model.push(content),
            Capture::None => {}
        }
    }

    fn end_string(&mut self) {
        match std::mem::replace(&mut self.capture, Capture::None) {
            Capture::None => {}
            // Keys compare ignoring ASCII case: some decoders (Go's) bind
            // `MODEL` to `model`.
            Capture::Key => {
                let key = self.key.whole();
                if self.escaped {
                    self.error = Some(PolicyError::EscapedKey);
                } else if key.is_some_and(|key| key.eq_ignore_ascii_case(b"model")) {
                    if self.found {
                        self.error = Some(PolicyError::Repeated);
                    }
                    self.model_next = true;
                } else if let Some(key) = key
                    && self
                        .output_token_fields
                        .iter()
                        .any(|k| k.as_bytes().eq_ignore_ascii_case(key))
                {
                    if self.output_tokens_seen {
                        self.error = Some(PolicyError::RepeatedOutputTokens);
                    }
                    self.output_tokens_seen = true;
                    self.output_tokens_next = true;
                } else if self.wants_stream && key == Some(b"stream") {
                    self.stream_next = true;
                }
            }
            Capture::Model => {
                if self.escaped || self.model.is_long() {
                    self.error = Some(PolicyError::Invalid);
                } else {
                    self.found = true;
                }
            }
        }
    }
}
