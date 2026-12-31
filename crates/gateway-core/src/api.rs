//! The native APIs Wye forwards, their endpoints, and the few things that
//! differ between them. Requests are never translated from one to the other.

use http::{HeaderMap, HeaderName};

use crate::route::RouteId;

/// Anthropic asks for this header on every request, and nobody else does.
pub const ANTHROPIC_VERSION: HeaderName = HeaderName::from_static("anthropic-version");

/// A native API, served by its own route: the format of its errors, of the
/// tokens an answer reports, and of the limit on them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    /// Anthropic Messages (the Anthropic route): Claude Code, the Anthropic
    /// SDKs, and agents that use them.
    Messages,
    /// OpenAI Responses (the OpenAI route): Codex and the OpenAI SDKs.
    Responses,
    /// OpenAI Chat Completions (the OpenAI route): OpenAI SDK clients and
    /// OpenAI-compatible agents.
    ChatCompletions,
    /// OpenAI's older Completions (the OpenAI route), which local servers
    /// still have: Chat Completions, but for the name of the token limit.
    Completions,
}

/// A proxied endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint {
    /// The native API whose formats it has.
    pub api: Api,
    /// Its path, however the client spelled it, or `/v1/*` for
    /// [`Kind::Other`].
    pub path: &'static str,
    /// What Wye knows about it.
    pub kind: Kind,
}

/// What Wye knows about an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Nothing, so its requests are passed on unread.
    Other,
    /// It uses no tokens that anyone pays for.
    Free,
    /// Its answers say how many tokens they took.
    Counted,
    /// Its answers do too, and a field of the request limits their length:
    /// an output-token ceiling applies.
    Limited,
}

/// The endpoints Wye knows, each for `POST`. None of them lists or deletes
/// what the provider's account keeps, so callers can share the account.
const ENDPOINTS: &[Endpoint] = {
    use Api::{ChatCompletions, Completions, Messages, Responses};
    use Kind::{Counted, Free, Limited};
    const fn at(path: &'static str, api: Api, kind: Kind) -> Endpoint {
        Endpoint { api, path, kind }
    }
    &[
        at("/v1/messages", Messages, Limited),
        at("/v1/messages/count_tokens", Messages, Free),
        at("/v1/responses", Responses, Limited),
        at("/v1/responses/compact", Responses, Counted),
        at("/v1/responses/input_tokens", Responses, Free),
        at("/v1/chat/completions", ChatCompletions, Limited),
        at("/v1/completions", Completions, Limited),
        at("/v1/embeddings", ChatCompletions, Counted),
        at("/v1/rerank", ChatCompletions, Counted),
        at("/v1/decisions", Responses, Counted),
        at("/v1/moderations", Responses, Free),
        at("/v1/images/generations", Responses, Counted),
        at("/v1/images/edits", Responses, Counted),
        at("/v1/images/variations", Responses, Counted),
        at("/v1/audio/speech", Responses, Counted),
        at("/v1/audio/transcriptions", Responses, Counted),
        at("/v1/audio/translations", Responses, Counted),
    ]
};

/// `path` without the `/v1` at its start, however many there are. Some
/// clients add it to the address they are given and others expect it there,
/// so a request comes with none, one, or two.
pub fn unversioned(mut path: &str) -> &str {
    while let Some(rest) = path
        .strip_prefix("/v1")
        .filter(|rest| rest.starts_with('/'))
    {
        path = rest;
    }
    path
}

/// The endpoint for `POST path`, if Wye knows it.
pub fn endpoint(path: &str) -> Option<Endpoint> {
    let path = unversioned(path);
    let mut known = ENDPOINTS.iter().copied();
    known.find(|endpoint| unversioned(endpoint.path) == path)
}

/// What `path` is if Wye doesn't know it: an endpoint of one of the APIs, or
/// `None` without a `/v1` in front, as for a browser's `/favicon.ico`. Only
/// `/models` counts without one too, since clients that have no `/v1` in
/// their address ask for that. `None` as well for a path that could lead out
/// of the provider's address in the config.
///
/// Both APIs have files and models, so `headers` tell whose they are.
pub fn other_endpoint(path: &str, headers: &HeaderMap) -> Option<Endpoint> {
    let rest = unversioned(path);
    let up = |segment: &str| segment.to_ascii_lowercase().replace("%2e", ".") == "..";
    if (rest == path && path != "/models") || rest.split('/').any(up) {
        return None;
    }
    let anthropic =
        headers.contains_key(ANTHROPIC_VERSION) || rest.split('/').nth(1) == Some("messages");
    Some(Endpoint {
        api: if anthropic {
            Api::Messages
        } else {
            Api::Responses
        },
        path: "/v1/*",
        kind: Kind::Other,
    })
}

impl Endpoint {
    /// Whether its answers cost something, so that an answer without counts
    /// is one whose cost nobody knows.
    pub fn costs(self) -> bool {
        matches!(self.kind, Kind::Counted | Kind::Limited)
    }
}

impl Api {
    /// The top-level request field that bounds generated tokens, as named
    /// in error messages and diagnostics.
    pub fn output_token_field(self) -> &'static str {
        match self {
            Self::Messages | Self::Completions => "max_tokens",
            Self::Responses => "max_output_tokens",
            Self::ChatCompletions => "max_completion_tokens",
        }
    }

    /// Every top-level field that bounds generated tokens: Chat Completions
    /// keeps the older `max_tokens` beside `max_completion_tokens`. A body
    /// naming two of them is refused, as one naming the same twice.
    pub(crate) fn output_token_fields(self) -> &'static [&'static str] {
        match self {
            Self::Messages | Self::Completions => &["max_tokens"],
            Self::Responses => &["max_output_tokens"],
            Self::ChatCompletions => &["max_completion_tokens", "max_tokens"],
        }
    }

    /// Whether an output-token ceiling refuses a request without the token
    /// field. Anthropic requires `max_tokens`, so the provider rejects such a
    /// request itself; on OpenAI's APIs the field is optional and its absence
    /// means the model's maximum, which no ceiling can allow.
    pub(crate) fn output_token_field_required(self) -> bool {
        self != Self::Messages
    }

    /// The route that serves this API.
    pub fn route(self) -> RouteId {
        match self {
            Self::Messages => RouteId::Anthropic,
            Self::Responses | Self::ChatCompletions | Self::Completions => RouteId::OpenAi,
        }
    }
}

#[cfg(test)]
mod tests {
    use http::HeaderValue;

    use super::*;

    #[test]
    fn an_endpoint_is_found_with_any_number_of_versions() {
        for &known in ENDPOINTS {
            let path = known.path;
            for spelled in [path.to_owned(), format!("/v1{path}"), path[3..].to_owned()] {
                assert_eq!(endpoint(&spelled), Some(known), "{spelled}");
            }
        }
        for unknown in [
            "",
            "/",
            "/v1",
            "/v1/",
            "/v1messages",
            "/v1/v1messages",
            "/v2/messages",
            "/v1/messages/",
            "/messages/v1",
            "//v1/messages",
        ] {
            assert_eq!(endpoint(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn another_endpoint_belongs_to_the_api_its_request_speaks() {
        let none = HeaderMap::new();
        let mut anthropic = HeaderMap::new();
        anthropic.insert(ANTHROPIC_VERSION, HeaderValue::from_static("2023-06-01"));
        let api = |path, headers| other_endpoint(path, headers).map(|e| (e.api, e.path, e.kind));
        let theirs = Some((Api::Messages, "/v1/*", Kind::Other));
        let ours = Some((Api::Responses, "/v1/*", Kind::Other));
        for path in ["/v1/files", "/v1/v1/files", "/v1/models", "/models"] {
            assert_eq!(api(path, &none), ours, "{path}");
            assert_eq!(api(path, &anthropic), theirs, "{path}");
        }
        for path in ["/v1/messages", "/v1/messages/batches/msgbatch_1"] {
            assert_eq!(api(path, &none), theirs, "{path}");
        }
        assert_eq!(api("/v1/messages_of_mine", &none), ours);
        for path in ["/", "/v1", "/v1beta/models", "/files", "/favicon.ico", "*"] {
            assert_eq!(api(path, &anthropic), None, "{path}");
        }
        for path in [
            "/v1/../v2/files",
            "/v1/files/..",
            "/v1/%2E%2e/admin",
            "/v1/.%2e",
        ] {
            assert_eq!(api(path, &none), None, "{path}");
        }
        assert_eq!(api("/v1/files/a..b", &none), ours);
    }
}
