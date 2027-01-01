//! What a request's headers say about the agent behind it: the program, the
//! session, the subagent, and the hints only Claude Code sends. Every agent
//! has names of its own, mapped here onto the same fields. Captured on the
//! request path and validated in the writer task (see
//! [`gateway_core::agent`]).

use gateway_core::agent::{self, Compaction, RequestClass};
use http::{HeaderMap, HeaderName, HeaderValue, header::USER_AGENT};
use serde::ser::{Serialize, SerializeSeq, Serializer};

/// Claude Code's session, read before any other.
pub(crate) const CLAUDE_CODE_SESSION_ID: HeaderName =
    HeaderName::from_static("x-claude-code-session-id");
/// The general name for a session, and the one the docs give to an app of
/// your own. OpenCode, Kilo Code, and Crush send it.
const SESSION_ID: HeaderName = HeaderName::from_static("x-session-id");
/// On the requests of an OpenCode or Kilo Code subagent: the session that
/// started it.
const PARENT_SESSION_ID: HeaderName = HeaderName::from_static("x-parent-session-id");
/// An OpenCode subagent's own id. Its [`SESSION_ID`] is the parent's.
const OPENCODE_SESSION_ID: HeaderName = HeaderName::from_static("x-opencode-session-id");

/// The headers that may name a session, on every API. The first that has a
/// value counts.
static SESSION_IDS: [HeaderName; 8] = [
    CLAUDE_CODE_SESSION_ID,
    PARENT_SESSION_ID,
    SESSION_ID,
    // Codex, and Pi on Responses.
    HeaderName::from_static("session-id"),
    HeaderName::from_static("x-grok-session-id"),
    // Goose.
    HeaderName::from_static("agent-session-id"),
    HeaderName::from_static("x-vibe-session-id"),
    // Pi and OpenClaw, by a setting of theirs.
    HeaderName::from_static("x-session-affinity"),
];

const AGENT_ID: HeaderName = HeaderName::from_static("x-claude-code-agent-id");
const PARENT_AGENT_ID: HeaderName = HeaderName::from_static("x-claude-code-parent-agent-id");
const REQUEST_CLASS: HeaderName = HeaderName::from_static("x-claude-code-request-class");
const AGENT_TYPE: HeaderName = HeaderName::from_static("x-claude-code-agent-type");
const COMPACTION: HeaderName = HeaderName::from_static("x-claude-code-compaction");
const CONTEXT_COMPACTED: HeaderName = HeaderName::from_static("x-claude-code-context-compacted");
const PROMPT_ID: HeaderName = HeaderName::from_static("x-claude-code-prompt-id");
const PREV_TOOL_DURATIONS: HeaderName =
    HeaderName::from_static("x-claude-code-prev-tool-durations");
/// Codex: the thread (one agent's conversation), its parent for spawned
/// threads, the subagent kind, and the client name (`codex_exec`,
/// `Codex Desktop`, ...).
const CODEX_THREAD_ID: HeaderName = HeaderName::from_static("thread-id");
const CODEX_PARENT_THREAD_ID: HeaderName = HeaderName::from_static("x-codex-parent-thread-id");
const CODEX_SUBAGENT: HeaderName = HeaderName::from_static("x-openai-subagent");
const ORIGINATOR: HeaderName = HeaderName::from_static("originator");

/// The agent headers of one request. Closed vocabularies are parsed here
/// (a few byte comparisons); open values are kept as received, sharing the
/// request's header bytes, and validated only when the record is written.
#[derive(Default)]
pub(crate) struct AgentHeaders {
    /// The whole `User-Agent`; the record keeps its first word.
    pub(super) user_agent: Option<HeaderValue>,
    /// The session the request belongs to, from the first of [`SESSION_IDS`].
    pub(crate) session_id: Option<HeaderValue>,
    pub(super) request_class: Option<RequestClass>,
    pub(super) compaction: Option<Compaction>,
    /// The first main-conversation request after a compaction
    /// (`x-claude-code-context-compacted`).
    pub(super) after_compaction: Option<Compaction>,
    pub(super) agent_id: Option<HeaderValue>,
    pub(super) parent_agent_id: Option<HeaderValue>,
    pub(super) agent_type: Option<HeaderValue>,
    pub(super) prompt_id: Option<HeaderValue>,
    pub(super) prev_tool_durations: Option<HeaderValue>,
}

/// A header's value, unless it is empty: Grok Build sends its session header
/// without one when it asks for a session's title.
fn value<'h>(headers: &'h HeaderMap, name: &HeaderName) -> Option<&'h HeaderValue> {
    headers.get(name).filter(|value| !value.is_empty())
}

impl AgentHeaders {
    /// Reads the headers of every agent, on every API. Claude Code always
    /// sends its session, and Codex its `originator`. Without them, their
    /// other headers aren't looked up: each lookup hashes the name, and most
    /// would find nothing.
    pub(crate) fn from_headers(headers: &HeaderMap) -> Self {
        let get = |name: HeaderName| value(headers, &name);
        let bytes = HeaderValue::as_bytes;
        let session = SESSION_IDS
            .iter()
            .find_map(|name| Some((name, value(headers, name)?)));
        let named_by = |name: HeaderName| session.is_some_and(|(found, _)| *found == name);
        let mut read = Self {
            user_agent: get(USER_AGENT).cloned(),
            session_id: session.map(|(_, id)| id.clone()),
            ..Self::default()
        };
        if named_by(CLAUDE_CODE_SESSION_ID) {
            let compaction = |name| get(name).map(|cause| Compaction::parse(bytes(cause)));
            read.request_class = get(REQUEST_CLASS).map(|class| RequestClass::parse(bytes(class)));
            read.compaction = compaction(COMPACTION);
            read.after_compaction = compaction(CONTEXT_COMPACTED);
            read.agent_id = get(AGENT_ID).cloned();
            read.parent_agent_id = get(PARENT_AGENT_ID).cloned();
            read.agent_type = get(AGENT_TYPE).cloned();
            read.prompt_id = get(PROMPT_ID).cloned();
            read.prev_tool_durations = get(PREV_TOOL_DURATIONS).cloned();
            return read;
        }
        if let Some(originator) = get(ORIGINATOR) {
            let start = bytes(originator).get(..5);
            let is_codex = start.is_some_and(|start| start.eq_ignore_ascii_case(b"codex"));
            let subagent = get(CODEX_SUBAGENT);
            read.request_class = subagent
                .map(|kind| RequestClass::from_codex_subagent(bytes(kind)))
                .or(is_codex.then_some(RequestClass::Main));
            read.agent_id = get(CODEX_THREAD_ID).cloned();
            read.parent_agent_id = get(CODEX_PARENT_THREAD_ID).cloned();
            read.agent_type = subagent.cloned();
        }
        if named_by(PARENT_SESSION_ID) {
            read.request_class = Some(RequestClass::Subagent);
            read.agent_id = get(OPENCODE_SESSION_ID).or(get(SESSION_ID)).cloned();
        }
        read
    }
}

/// The raw `x-claude-code-prev-tool-durations` value, parsed where it is
/// written (see [`agent::tool_durations`]).
#[derive(Clone, Copy)]
pub(super) struct ToolDurations<'a>(pub(super) &'a [u8]);

impl<'a> ToolDurations<'a> {
    pub(super) fn iter(self) -> impl Iterator<Item = (std::borrow::Cow<'a, str>, u64)> {
        agent::tool_durations(self.0)
    }
}

/// A list of `{"name": ..., "ms": ...}` objects.
impl Serialize for ToolDurations<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(serde::Serialize)]
        struct Entry<'n> {
            name: &'n str,
            ms: u64,
        }
        let mut seq = serializer.serialize_seq(None)?;
        for (name, ms) in self.iter() {
            seq.serialize_element(&Entry { name: &name, ms })?;
        }
        seq.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The headers agents sent on December 30, 2026, with shorter ids: the
    /// agent, its headers, and the session, class, and agent id read from
    /// them.
    #[rustfmt::skip]
    const RECORDED: &[(&str, &str, &str, &str, &str)] = &[
        ("Claude Code 2.1.358", "x-claude-code-session-id=s x-claude-code-request-class=main",
            "s", "main", ""),
        ("Claude Code, subagent", "x-claude-code-session-id=s x-claude-code-agent-id=a \
            x-claude-code-agent-type=general-purpose x-claude-code-request-class=subagent",
            "s", "subagent", "a"),
        ("Codex 0.180.0", "originator=codex_exec session-id=s thread-id=s x-client-request-id=s",
            "s", "main", "s"),
        ("Codex, subagent", "originator=codex_exec session-id=s thread-id=t \
            x-client-request-id=t x-codex-parent-thread-id=s x-openai-subagent=collab_spawn",
            "s", "subagent", "t"),
        ("OpenCode 2.7.0", "x-opencode-session=s x-opencode-session-id=s x-session-affinity=s \
            x-session-id=s x-opencode-client=cli x-opencode-project=p",
            "s", "", ""),
        ("OpenCode, subagent", "x-opencode-parent-session-id=s x-opencode-session=s \
            x-opencode-session-id=a x-parent-session-id=s x-session-affinity=s x-session-id=s \
            x-opencode-client=cli x-opencode-project=p",
            "s", "subagent", "a"),
        ("Kilo Code 7.11.3", "x-session-affinity=s x-session-id=s",
            "s", "", ""),
        ("Kilo Code, Responses", "originator=opencode session-id=s x-session-affinity=s \
            x-session-id=s",
            "s", "", ""),
        ("Kilo Code, subagent", "x-parent-session-id=s x-session-affinity=a x-session-id=a",
            "s", "subagent", "a"),
        ("Crush 1.2.1", "x-session-affinity=s x-session-id=s",
            "s", "", ""),
        ("Goose 1.64.0", "agent-session-id=20261230_1",
            "20261230_1", "", ""),
        ("Grok Build 1.0.122", "x-grok-session-id=s x-grok-agent-id=kind",
            "s", "", ""),
        ("Grok Build, title", "x-grok-session-id= x-grok-agent-id=",
            "", "", ""),
        ("Mistral Vibe 3.2.9", "x-affinity=s x-vibe-session-id=s",
            "s", "", ""),
        ("Pi 1.12.0, Responses", "session-id=s x-client-request-id=s",
            "s", "", ""),
        ("Pi, by a setting", "session_id=s x-client-request-id=s x-session-affinity=s",
            "s", "", ""),
        ("OpenClaw 2026.12.24, by a setting", "x-session-affinity=s",
            "s", "", ""),
        ("Hermes Agent 1.1.2 and Qwen Code 0.35.0, by a setting", "x-session-id=s",
            "s", "", ""),
        ("Copilot CLI 1.0.126", "x-interaction-type=conversation-user",
            "", "", ""),
    ];

    /// The session, class, and agent id read from `headers`.
    fn read(headers: &str) -> [String; 3] {
        let headers: HeaderMap = headers
            .split_whitespace()
            .map(|header| {
                let (name, value) = header.split_once('=').unwrap();
                (name.parse::<HeaderName>().unwrap(), value.parse().unwrap())
            })
            .collect();
        let text = |value: Option<&HeaderValue>| {
            assert!(value.is_none_or(|v| !v.is_empty()), "an empty value counts");
            value.map_or(String::new(), |v| v.to_str().unwrap().to_owned())
        };
        let read = AgentHeaders::from_headers(&headers);
        [
            text(read.session_id.as_ref()),
            read.request_class.map_or("", RequestClass::as_str).into(),
            text(read.agent_id.as_ref()),
        ]
    }

    #[test]
    fn reads_what_agents_really_send() {
        for (agent, headers, session, class, agent_id) in RECORDED {
            assert_eq!(read(headers), [*session, class, agent_id], "{agent}");
        }
    }

    /// Kilo Code sends an `originator` on Responses, as Codex does.
    #[test]
    fn a_subagent_is_known_next_to_an_originator() {
        let subagent = "originator=opencode session-id=a x-parent-session-id=s x-session-id=a";
        assert_eq!(read(subagent), ["s", "subagent", "a"]);
    }

    #[test]
    fn the_main_thread_is_known_for_every_codex_client() {
        for (originator, class) in [
            ("codex-tui", Some(RequestClass::Main)),
            ("Codex Desktop", Some(RequestClass::Main)),
            ("code", None),
            ("opencode", None),
        ] {
            let headers = HeaderMap::from_iter([(ORIGINATOR, originator.parse().unwrap())]);
            let read = AgentHeaders::from_headers(&headers).request_class;
            assert_eq!(read, class, "{originator}");
        }
    }
}
