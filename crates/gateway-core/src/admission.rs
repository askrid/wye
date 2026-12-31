//! Admission: what config and a gateway token decide about one request, from
//! its headers ([`check_local_client`], [`check_readable`]) and its body,
//! before and once its `model` is read ([`BodyChecks`]), and which upstreams
//! get it ([`choose`]).
//!
//! `serve` (`crates/wye/src/gateway.rs` and `gateway/admit.rs`) and `wye
//! explain` both decide through these, so an offline answer cannot drift
//! from the server's. Reading the body (holding it, splicing an alias in)
//! stays with the caller; this module only decides.

use std::{fmt, sync::Arc};

use http::{
    HeaderMap, HeaderName, HeaderValue,
    header::{CONTENT_ENCODING, CONTENT_TYPE, HOST, ORIGIN, UPGRADE},
};

use crate::{
    alias::Aliases,
    api::{Api, Endpoint, Kind},
    config::{Provider, is_loopback_host},
    policy::{self, ModelPattern, PolicyError, PolicyScanner},
    route::{Ranking, Route, RouteId},
    token::Identity,
};

/// Sent by browsers only: where the request comes from relative to its
/// target; `none` when the user started it (typed the URL).
const SEC_FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");

/// Whether a gateway without `[auth]` serves a request with `headers`.
///
/// Without gateway tokens, being on this machine is the credential, and a
/// web page the user visits runs on this machine too: through DNS
/// rebinding (a name of the attacker's that resolves to `127.0.0.1`) its
/// script can reach the loopback port, spend the provider key Wye holds or
/// the credential the caller forwards, and read the replies. Such a request
/// names the attacker's host in `Host`; a cross-origin one carries `Origin`
/// or `Sec-Fetch-Site`. Programs (Claude Code, Codex, the SDKs) send their
/// base URL's loopback host and neither header. A missing `Host` is refused
/// too: HTTP/1.1 requires one, and every client sends it.
pub fn check_local_client(headers: &HeaderMap) -> Result<(), Refusal> {
    let loopback = headers
        .get(HOST)
        .and_then(|host| host.to_str().ok())
        .is_some_and(is_loopback_authority);
    let from_page = headers.contains_key(ORIGIN)
        || headers
            .get_all(SEC_FETCH_SITE)
            .iter()
            .any(|site| site.as_bytes() != b"none");
    if loopback && !from_page {
        Ok(())
    } else {
        Err(Refusal::WebPage)
    }
}

/// Whether a `Host` value (a host and an optional port) names this
/// machine: `localhost`, `127.0.0.1`, or `[::1]`. Allocates nothing.
fn is_loopback_authority(authority: &str) -> bool {
    let (host, port) = match authority.strip_prefix('[') {
        // An IPv6 literal: `[::1]` or `[::1]:8080`.
        Some(rest) => match rest.split_once(']') {
            Some((host, "")) => (host, ""),
            Some((host, after)) => match after.strip_prefix(':') {
                Some(port) => (host, port),
                None => return false,
            },
            None => return false,
        },
        None => authority.split_once(':').unwrap_or((authority, "")),
    };
    port.bytes().all(|b| b.is_ascii_digit()) && is_loopback_host(host)
}

/// Whether a gateway passes on a request with `headers` for `endpoint`, where
/// `shared` says whether it has `[auth]`.
///
/// Its callers then share the account behind the provider key. An endpoint
/// Wye doesn't know could show one what another stored there, or delete it.
pub fn check_endpoint(
    endpoint: Endpoint,
    headers: &HeaderMap,
    shared: bool,
) -> Result<(), Refusal> {
    // Java's own client asks for `h2c` along with an ordinary request.
    let websocket = |v: &HeaderValue| v.as_bytes().eq_ignore_ascii_case(b"websocket");
    match endpoint.kind {
        Kind::Free | Kind::Counted | Kind::Limited => Ok(()),
        Kind::Other if headers.get(UPGRADE).is_some_and(websocket) => Err(Refusal::WebSocket),
        Kind::Other if shared => Err(Refusal::Shared),
        Kind::Other => Ok(()),
    }
}

/// Whether the body is a form, as endpoints that take a sound or a picture
/// want it.
fn is_form(headers: &HeaderMap) -> bool {
    const FORM: &[u8] = b"multipart/form-data";
    let content_type = headers.get(CONTENT_TYPE).map(HeaderValue::as_bytes);
    content_type
        .and_then(|value| value.get(..FORM.len()))
        .is_some_and(|start| start.eq_ignore_ascii_case(FORM))
}

/// Whether a body with `headers` means the same to Wye and to the provider.
///
/// Wye checks UTF-8 JSON, and a provider that honours a content encoding or
/// another charset could find other keys in the same bytes.
pub fn check_readable(headers: &HeaderMap) -> Result<(), Refusal> {
    // Every line and every listed coding: a provider may apply any of them.
    let encoded = headers.get_all(CONTENT_ENCODING).iter().any(|v| {
        v.to_str().map_or(true, |v| {
            v.split(',')
                .any(|coding| !coding.trim().eq_ignore_ascii_case("identity"))
        })
    });
    if encoded {
        return Err(Refusal::Compressed);
    }
    let mut types = headers.get_all(CONTENT_TYPE).iter();
    let content_type = types.next();
    // Every parameter, and a value that cannot be read counts against it.
    let other_charset = content_type.is_some_and(|v| {
        v.to_str().map_or(true, |v| {
            v.split(';').skip(1).any(|param| {
                param.split_once('=').is_some_and(|(name, value)| {
                    let value = value.trim().trim_matches('"');
                    name.trim().eq_ignore_ascii_case("charset")
                        && !value.eq_ignore_ascii_case("utf-8")
                        && !value.eq_ignore_ascii_case("utf8")
                })
            })
        })
    });
    // Which of two types a provider reads is not defined.
    if other_charset || types.next().is_some() {
        return Err(Refusal::NotUtf8);
    }
    Ok(())
}

/// The upstreams of `route` that get a request to an endpoint of `kind`, in
/// the order it tries them. `key` is its affinity key, `model` the one that
/// runs, and `sent` the client's name for that.
pub fn choose(
    route: &Route,
    kind: Kind,
    key: &[u8],
    model: Option<&str>,
    sent: Option<&str>,
) -> Result<Ranking, Refusal> {
    let ranking = match kind {
        Kind::Other => route.fixed(),
        Kind::Free | Kind::Counted | Kind::Limited => route.rank(key, model),
    };
    ranking.ok_or_else(|| match (kind, sent) {
        // Vertex AI has models and nothing else, and wants to know which one.
        (Kind::Other, _) => Refusal::NotProxied,
        (_, None) => Refusal::Invalid(PolicyError::Missing),
        (_, Some(sent)) => Refusal::Unserved(sent.into()),
    })
}

/// The checks that apply to one request's body, and what has to be read of it.
#[derive(Debug, Clone, Copy)]
pub struct BodyChecks<'a> {
    /// The API whose format it has.
    pub api: Api,
    /// `[auth] models`: models any gateway token may use.
    pub configured: Option<&'a [ModelPattern]>,
    /// The token's own list, which can only narrow `configured`.
    pub granted: Option<&'a [ModelPattern]>,
    /// The output-token ceiling, the stricter of config's and the
    /// token's; `None` for an endpoint whose output no field limits.
    pub output_ceiling: Option<u64>,
    /// `[[aliases]]`, applied before the model is checked.
    pub aliases: Option<&'a Aliases>,
    /// The route reads the model, to choose the upstream or to give a
    /// provider its own id for it ([`Route::reads_model`]).
    pub route_reads_model: bool,
    /// The route reads `stream`, which an upstream wants in the address
    /// ([`Route::reads_stream`]).
    pub route_reads_stream: bool,
}

impl<'a> BodyChecks<'a> {
    /// The checks config's `[auth]` and `aliases`, and `identity`, set for
    /// one request to `endpoint`, which `route` serves.
    pub fn new(
        configured: Option<&'a [ModelPattern]>,
        configured_max_output_tokens: Option<u64>,
        aliases: Option<&'a Aliases>,
        identity: Option<&'a Identity>,
        endpoint: Endpoint,
        route: &Route,
    ) -> Self {
        // The same endpoints can stream.
        let limited = endpoint.kind == Kind::Limited;
        let output_ceiling = limited
            .then(|| {
                policy::output_ceiling(
                    configured_max_output_tokens,
                    identity.and_then(|i| i.max_output_tokens),
                )
            })
            .flatten();
        Self {
            api: endpoint.api,
            configured,
            granted: identity.and_then(|i| i.models.as_deref()),
            output_ceiling,
            aliases,
            route_reads_model: route.reads_model(),
            route_reads_stream: limited && route.reads_stream(),
        }
    }

    /// What reads the body. It reads the output-token field only when a
    /// ceiling applies, so a value only a ceiling would mind is not refused.
    pub fn scanner(&self) -> PolicyScanner {
        let mut scanner = PolicyScanner::for_api(self.api);
        if self.output_ceiling.is_none() {
            scanner = scanner.without_token_field();
        }
        if self.route_reads_stream {
            scanner = scanner.with_stream();
        }
        scanner
    }

    /// Whether a body with `headers` is held until its `model` is read;
    /// otherwise it is forwarded unread. Wye reads JSON alone, so it refuses
    /// a form that has to be checked, and leaves any other form as it is.
    pub fn hold(&self, headers: &HeaderMap) -> Result<bool, Refusal> {
        match (self.checks_rest(), is_form(headers)) {
            (true, true) => Err(Refusal::Form),
            (false, true) => Ok(false),
            (checks_rest, false) => {
                Ok(checks_rest || self.aliases.is_some() || self.route_reads_model)
            }
        }
    }

    /// Whether a request has to name its model: not every endpoint wants one,
    /// but a permission needs one to look at.
    pub fn needs_model(&self) -> bool {
        self.configured.is_some() || self.granted.is_some()
    }

    /// Whether the rest of the body is checked as it streams (a repeated
    /// `model`, an output-token field after the hold): for permissions and
    /// ceilings, not for an alias or the route alone, since lexing the rest
    /// costs CPU per uploaded MB.
    pub fn checks_rest(&self) -> bool {
        self.needs_model() || self.output_ceiling.is_some()
    }

    /// The alias `sent` names and the model it resolves to for `subject`;
    /// `None` when `sent` is no alias and runs as it is.
    pub fn resolve(
        &self,
        sent: &str,
        subject: Option<&str>,
    ) -> Option<(&'a Arc<str>, &'a Arc<str>)> {
        let alias = self.aliases?.get(sent)?;
        Some((alias.name(), alias.model_for(subject)))
    }

    /// Whether the token may use `model`, the model that runs (an
    /// alias already resolved). The refusal names the model as the client
    /// sent it (`sent`): what an alias maps to is config's business.
    pub fn permit(&self, model: &str, sent: &str) -> Result<(), Refusal> {
        if policy::permitted(self.configured, self.granted, model) {
            Ok(())
        } else {
            Err(Refusal::Model(sent.into()))
        }
    }

    /// The output-token check ([`OutputCeiling::check`]).
    pub fn check_output_ceiling(
        &self,
        requested: Option<u64>,
        body_read: bool,
    ) -> Result<(), Refusal> {
        self.ceiling()
            .and_then(|ceiling| ceiling.check(requested, body_read))
            .map_or(Ok(()), |e| Err(Refusal::OutputCeiling(e)))
    }

    /// The output-token ceiling, if one applies.
    pub fn ceiling(&self) -> Option<OutputCeiling> {
        let api = self.api;
        self.output_ceiling
            .map(|limit| OutputCeiling { api, limit })
    }
}

/// One request's output-token ceiling, on its API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputCeiling {
    /// The request's API, which names its output-token field.
    pub api: Api,
    /// The most output tokens the request may ask for.
    pub limit: u64,
}

impl OutputCeiling {
    /// The check as a body is read: a value is final once read, a missing
    /// field only once `body_read` (the whole body was read without one).
    pub fn check(self, requested: Option<u64>, body_read: bool) -> Option<OutputCeilingError> {
        let refused = match requested {
            Some(requested) => requested > self.limit,
            None => body_read && self.api.output_token_field_required(),
        };
        refused.then_some(OutputCeilingError {
            field: self.api.output_token_field(),
            requested,
            limit: self.limit,
        })
    }
}

/// A policy refusal, wherever it is decided: the status, error type, and
/// message are the same from `serve` and from `wye explain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The body's `model` or a top-level key cannot be checked, or the
    /// output-token field is malformed.
    Invalid(PolicyError),
    /// The token may not use this model, as the client named it.
    Model(Box<str>),
    /// The output-token maximum is above the ceiling, or missing where the
    /// ceiling requires it.
    OutputCeiling(OutputCeilingError),
    /// An endpoint of an API that no upstream serves.
    NoRoute(RouteId),
    /// A model that no upstream of the route serves, as the client named it.
    Unserved(Box<str>),
    /// A path or method the gateway does not proxy.
    NotProxied,
    /// An endpoint that a gateway with `[auth]` doesn't pass on
    /// ([`check_endpoint`]).
    Shared,
    /// A WebSocket. Codex goes on with ordinary requests after this answer,
    /// and tries a few times more after any other.
    WebSocket,
    /// A missing or invalid gateway token.
    Unauthenticated,
    /// A body past `server.max_request_body_bytes`, declared or sent.
    TooLarge,
    /// A compressed body that has to be read ([`check_readable`]).
    Compressed,
    /// A body that has to be read and may not be UTF-8 ([`check_readable`]).
    NotUtf8,
    /// A body that has to be read and is a form ([`BodyChecks::hold`]).
    Form,
    /// A request a web page may have sent, to a gateway without `[auth]`
    /// ([`check_local_client`]).
    WebPage,
}

impl Refusal {
    /// The HTTP status the refusal is answered with.
    pub fn status(&self) -> u16 {
        match self {
            Self::Invalid(_) => 400,
            Self::Unauthenticated => 401,
            Self::Model(_) | Self::OutputCeiling(_) | Self::WebPage | Self::Form => 403,
            Self::NoRoute(_) | Self::Unserved(_) | Self::NotProxied | Self::Shared => 404,
            Self::TooLarge => 413,
            Self::Compressed | Self::NotUtf8 => 415,
            Self::WebSocket => 426,
        }
    }

    /// The message of a refusal that never varies, so a response needs no
    /// formatting. A token failure has one message for every reason: the
    /// reason is not the caller's business.
    pub fn fixed_message(&self) -> Option<&'static str> {
        match self {
            Self::NotProxied => Some("unsupported endpoint"),
            Self::Shared => Some(
                "the callers of this gateway share an account, so it passes on nothing that \
                 could show or delete what another one stored there",
            ),
            Self::WebSocket => Some("Wye passes on no WebSockets, only ordinary requests"),
            Self::Unauthenticated => Some("invalid or missing gateway token"),
            Self::TooLarge => Some("request body exceeds the gateway limit"),
            Self::Compressed => Some("the request body must not be compressed"),
            Self::NotUtf8 => Some("the request body must be UTF-8 JSON"),
            Self::Form => {
                Some("this gateway allows only some models, and can't read which one a form names")
            }
            Self::WebPage => Some(
                "a gateway without [auth] serves programs on this machine, not web pages: \
                 a request needs a loopback Host and no Origin header",
            ),
            Self::Invalid(_)
            | Self::Model(_)
            | Self::OutputCeiling(_)
            | Self::NoRoute(_)
            | Self::Unserved(_) => None,
        }
    }

    /// Anthropic's error type; on OpenAI's APIs the `code`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Invalid(_) | Self::Compressed | Self::NotUtf8 | Self::WebSocket => {
                "invalid_request_error"
            }
            Self::Unauthenticated => "authentication_error",
            Self::Model(_) | Self::OutputCeiling(_) | Self::WebPage | Self::Form => {
                "permission_error"
            }
            Self::NoRoute(_) | Self::Unserved(_) | Self::NotProxied | Self::Shared => {
                "not_found_error"
            }
            Self::TooLarge => "request_too_large",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(e) => f.write_str(e.as_str()),
            Self::Model(model) => write!(f, "this gateway token may not use the model {model:?}"),
            Self::OutputCeiling(e) => e.fmt(f),
            Self::NoRoute(route) => write!(
                f,
                "no upstream serves {}: add an [[upstreams]] entry with provider = {:?}",
                route.label(),
                Provider::of_route(*route).as_str()
            ),
            Self::Unserved(model) => write!(
                f,
                "no upstream serves the model {model:?}: add it to the models of an \
                 [[upstreams]] entry"
            ),
            Self::NotProxied
            | Self::Shared
            | Self::WebSocket
            | Self::Unauthenticated
            | Self::TooLarge
            | Self::Compressed
            | Self::NotUtf8
            | Self::Form
            | Self::WebPage => f.write_str(self.fixed_message().unwrap_or_default()),
        }
    }
}

/// An output-token maximum above the request's ceiling, or missing where
/// the ceiling requires it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputCeilingError {
    /// The output-token field's name.
    pub field: &'static str,
    /// `None`: the request did not set the field.
    pub requested: Option<u64>,
    /// The ceiling.
    pub limit: u64,
}

impl fmt::Display for OutputCeilingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.requested {
            Some(requested) => write!(
                f,
                "{} {requested} exceeds the output-token ceiling of {}",
                self.field, self.limit
            ),
            None => write!(
                f,
                "{} is required: the output-token ceiling is {}",
                self.field, self.limit
            ),
        }
    }
}

impl std::error::Error for OutputCeilingError {}

#[cfg(test)]
mod tests;
