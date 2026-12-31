//! `wye.toml` parsing and validation.
//!
//! Raw TOML is parsed into private `Raw*` types and validated once into public
//! types whose invariants later code relies on. Secrets and files are
//! referenced by environment variable name or path ([`Secret`]) and never read
//! here.

use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    time::Duration,
};

use http::{
    HeaderName, Uri,
    header::{
        CONNECTION, PROXY_AUTHENTICATE, PROXY_AUTHORIZATION, TE, TRAILER, TRANSFER_ENCODING,
        UPGRADE,
    },
    uri::{Authority, Scheme},
};

mod auth;
mod secret;
mod upstream;
mod validate;

pub use auth::{Algorithm, Auth, Grant, IdentityProvider, KeySource, Token};
pub use secret::Secret;
pub use upstream::{HeaderText, ModelPrefix, Provider, ProviderKey, Upstream, UpstreamHttpVersion};

use crate::{
    alias::Aliases,
    api::Api,
    policy::ModelPattern,
    pricing::Pricing,
    route::{Route, RouteId},
    upgrade::{NoRules, Target},
};

/// The default `server.listen`: this machine only, on a port that IANA has
/// assigned to nobody and that no system picks by itself.
pub const DEFAULT_LISTEN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9930);
/// Anthropic's own limit when this was chosen; it now takes 128 MB.
const DEFAULT_MAX_REQUEST_BODY_BYTES: u64 = 32 * 1024 * 1024;
const DEFAULT_SHUTDOWN_GRACE: Duration = Duration::from_secs(30);
/// Generous for one process: an idle Claude Code stream costs Wye tens of KB.
const DEFAULT_MAX_CONCURRENT_REQUESTS: usize = 10_000;
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Non-streaming generations send no headers until they complete.
const DEFAULT_RESPONSE_HEADER_TIMEOUT: Duration = Duration::from_secs(600);
/// Must exceed the provider's SSE `ping` interval during long thinking pauses.
const DEFAULT_STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Local use needs no drain; behind a load balancer, set it above the
/// health-check interval.
const DEFAULT_DRAIN_DELAY: Duration = Duration::ZERO;
/// The most open client connections, about a million: Linux's default
/// ceiling on one process's open files (`fs.nr_open`).
pub const MAX_CONNECTIONS: usize = 1 << 20;
/// Headers that apply to a single connection (RFC 9110 §7.6.1). Wye never
/// passes one on, and no config can set one.
pub const HOP_BY_HOP: [HeaderName; 9] = [
    CONNECTION,
    HeaderName::from_static("keep-alive"),
    HeaderName::from_static("proxy-connection"),
    PROXY_AUTHENTICATE,
    PROXY_AUTHORIZATION,
    TE,
    TRAILER,
    TRANSFER_ENCODING,
    UPGRADE,
];
/// Request bytes kept so failover can resend them, across all requests of a
/// process; beyond it, a request goes without failover, never refused.
pub const MAX_TOTAL_KEPT_BYTES: u64 = 256 * 1024 * 1024;
/// A client that accepts no response bytes this long is disconnected, which
/// cancels its upstream request: a client that stops reading would
/// otherwise hold its stream and buffers indefinitely.
pub const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(60);
/// Default `sample_percent` of upgrade checks: every session.
pub const DEFAULT_SAMPLE_PERCENT: u8 = 100;

/// Validated gateway configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// The listener and its limits, from `[server]`.
    pub server: Server,
    /// Where each API's requests go, from `[[upstreams]]`; at least one
    /// route.
    pub routes: Routes,
    /// Gateway tokens callers must present. Without it, Wye listens on
    /// loopback only.
    pub auth: Option<Auth>,
    /// Where records and metrics go besides the usage log.
    pub telemetry: Telemetry,
    /// Models listed at `GET /v1/models`. Without it the provider answers
    /// there, or with `auth` nobody.
    pub discovery: Option<Discovery>,
    /// `[[aliases]]`: names clients send, resolved to the model that runs.
    pub aliases: Option<Aliases>,
    /// `[pricing]`: prices that come before the ones built in
    /// ([`crate::pricing::find`]).
    pub pricing: Option<Pricing>,
    /// `[upgrade_check]`: which requests each target model would reject.
    pub upgrade_check: Option<UpgradeCheck>,
}

/// One route per native API: the config's [`Route`]s, or what a runtime
/// builds from each. Each `[[upstreams]]` entry is in the route its
/// provider serves ([`Provider::route`]).
#[derive(Debug, Clone)]
pub struct Routes<T = Route> {
    /// Anthropic Messages: the upstreams of providers `anthropic`,
    /// `claude-platform-aws`, and `bedrock`.
    pub anthropic: Option<T>,
    /// OpenAI Responses and Chat Completions: the upstreams of provider
    /// `openai`.
    pub openai: Option<T>,
}

impl<T> Routes<T> {
    /// The route serving `api`, if configured.
    pub fn get(&self, api: Api) -> Option<&T> {
        self.route(api.route())
    }

    /// The route `id`, if configured.
    pub fn route(&self, id: RouteId) -> Option<&T> {
        match id {
            RouteId::Anthropic => self.anthropic.as_ref(),
            RouteId::OpenAi => self.openai.as_ref(),
        }
    }

    /// Every configured route with its id, Anthropic's first.
    pub fn iter(&self) -> impl Iterator<Item = (RouteId, &T)> {
        RouteId::ALL
            .into_iter()
            .filter_map(|id| self.route(id).map(|route| (id, route)))
    }

    /// Each route through `build`, Anthropic's first; the first error ends it.
    pub fn try_map<U, E>(&self, mut build: impl FnMut(&T) -> Result<U, E>) -> Result<Routes<U>, E> {
        Ok(Routes {
            anthropic: self.anthropic.as_ref().map(&mut build).transpose()?,
            openai: self.openai.as_ref().map(&mut build).transpose()?,
        })
    }
}

impl Routes {
    /// Every upstream of every route, in [`Self::iter`] order.
    pub fn upstreams(&self) -> impl Iterator<Item = &Upstream> {
        self.iter().flat_map(|(_, route)| route.upstreams())
    }
}

/// Most `upgrade_check.targets`.
pub(crate) const MAX_UPGRADE_TARGETS: usize = 16;

/// Upgrade checks on a sample of requests.
#[derive(Debug, Clone)]
pub struct UpgradeCheck {
    /// Models an alias or a client may move to; unique.
    pub targets: Box<[Target]>,
    /// Share of sessions checked (by session id, else token subject), every
    /// request of each.
    pub sample_percent: u8,
}

/// Most catalog entries: Claude Code asks for `limit=1000`, and Wye serves
/// one page.
pub(crate) const MAX_DISCOVERY_MODELS: usize = 1000;
/// Longest `display_name` or `description`.
pub(crate) const MAX_DISCOVERY_TEXT_BYTES: usize = 1024;

/// The model catalog served at `GET /v1/models`, filtered per caller by
/// model permissions.
#[derive(Debug, Clone)]
pub struct Discovery {
    /// In listing order; ids are unique.
    pub models: Vec<DiscoveredModel>,
}

/// One `[discovery] models` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredModel {
    /// The model name clients send; Claude Code keeps only ids containing
    /// `claude` or `anthropic`.
    pub id: String,
    /// The name clients show, at most 1,024 bytes.
    pub display_name: Option<String>,
    /// A line clients show beside it, at most 1,024 bytes.
    pub description: Option<String>,
}

/// Where records and metrics go besides the usage log (`[telemetry]`).
#[derive(Debug, Clone, Default)]
pub struct Telemetry {
    /// The collector that gets both, from `otlp_endpoint`.
    pub otlp: Option<Otlp>,
    /// Where Prometheus can read the metrics, without a token.
    pub prometheus_listen: Option<SocketAddr>,
}

/// OTLP export: each usage record is also sent as an OTLP log record and a
/// span, and aggregated into OTLP metrics.
#[derive(Debug, Clone)]
pub struct Otlp {
    /// Logs endpoint: the configured base URL with `/v1/logs` appended.
    pub logs_uri: Uri,
    /// Metrics endpoint: the base URL with `/v1/metrics` appended.
    pub metrics_uri: Uri,
    /// Traces endpoint: the base URL with `/v1/traces` appended.
    pub traces_uri: Uri,
    /// Extra request headers, in the OpenTelemetry format
    /// `key1=value1,key2=value2` (for example a backend API key).
    pub headers: Option<Secret>,
    /// `service.name` resource attribute.
    pub service_name: String,
}

/// The files of the gateway's own certificate, both PEM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Certificate {
    /// The certificate, and after it those that lead to its CA.
    pub cert_file: PathBuf,
    /// The private key that belongs to it.
    pub key_file: PathBuf,
}

/// The listener and its limits (`[server]`).
#[derive(Debug, Clone)]
pub struct Server {
    /// A loopback address unless `[auth]` is set.
    pub listen: SocketAddr,
    /// What HTTPS needs. With it, other machines can't use plain HTTP.
    pub certificate: Option<Certificate>,
    /// Largest request body; a larger one is refused with `413`.
    pub max_request_body_bytes: u64,
    /// Requests in flight (until their response body ends) before new
    /// ones are answered with an overload error instead of queueing.
    pub max_concurrent_requests: usize,
    /// After a shutdown signal, `/readyz` fails but connections are still
    /// accepted for this long, so load balancers stop routing here before
    /// new connections are refused. Zero for local use.
    pub drain_delay: Duration,
    /// After the drain delay, active requests get this long to finish.
    pub shutdown_grace: Duration,
}

impl Server {
    /// Request bytes held across all requests while reading `model`; beyond
    /// it, requests are answered with an overload error. Twice
    /// `max_request_body_bytes`: a body that names its model last is held
    /// whole, and with a smaller budget it would be refused, and retried,
    /// forever.
    pub fn max_total_held_bytes(&self) -> u64 {
        self.max_request_body_bytes.saturating_mul(2)
    }

    /// Open client connections, idle ones included; at the limit, Wye
    /// accepts no more until one closes, and new ones wait in the kernel's
    /// listen queue. Twice `max_concurrent_requests`, for the idle
    /// connections clients keep, at most [`MAX_CONNECTIONS`].
    pub fn max_connections(&self) -> usize {
        self.max_concurrent_requests
            .saturating_mul(2)
            .min(MAX_CONNECTIONS)
    }
}

/// Why a config is refused. A `&'static str` names the config key, as in
/// `server.drain_delay`; [`fmt::Display`] writes the message the CLI shows.
/// It doesn't repeat a value that may be a key pasted in the wrong place, or a
/// URL with a password in it: messages end up in logs that others read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// Not TOML, or not the config's shape: the line, and what the TOML
    /// parser says.
    Parse(String),
    /// An address to listen at that is not an IP address and a port.
    InvalidListen {
        /// The config key.
        field: &'static str,
        /// What it says.
        text: String,
    },
    /// `server.listen` is not loopback, and there is no `[auth]`.
    NonLoopbackListen(SocketAddr),
    /// A problem in `[auth]`.
    Auth(String),
    /// A URL that is invalid, or not allowed where it is.
    InvalidUrl {
        /// The config key.
        field: &'static str,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// A secret's `env` that is not an environment variable name.
    InvalidEnvName(&'static str),
    /// A secret naming no source, or several.
    Secret(&'static str),
    /// An empty string or path.
    Empty(&'static str),
    /// Zero where the value must be positive.
    Zero(&'static str),
    /// Not a duration as [`crate::duration::parse`] reads one.
    Duration(&'static str),
    /// A duration longer than `max`.
    TooLong {
        /// The config key.
        field: &'static str,
        /// The longest allowed.
        max: Duration,
    },
    /// A sampling share outside 1-100.
    Percent(&'static str),
    /// A model in `upgrade_check.targets` that Wye has no rules for.
    UpgradeTarget(NoRules),
    /// Any other problem, as a whole message.
    Invalid(&'static str),
    /// A problem with the upstreams that serve one route.
    Route {
        /// The route.
        route: RouteId,
        /// What is wrong, as a predicate: "takes at most 16 upstreams".
        problem: &'static str,
    },
    /// A problem with one of an upstream's `headers`.
    Header {
        /// Its name, as the config has it.
        name: String,
        /// The problem.
        error: Box<ConfigError>,
    },
    /// A problem in one `[[upstreams]]` entry.
    Upstream {
        /// The entry's id, written or by default, or its place: `#1`.
        id: String,
        /// The problem.
        error: Box<ConfigError>,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(msg) => write!(f, "invalid configuration: {msg}"),
            Self::InvalidListen { field, text } => write!(
                f,
                "{field}: {text:?} is not an IP address and a port, such as {DEFAULT_LISTEN}"
            ),
            Self::NonLoopbackListen(addr) => write!(
                f,
                "server.listen: {addr} is not a loopback address, so callers need tokens; make one \
                 with `wye token <name>`"
            ),
            Self::Auth(msg) => write!(f, "auth: {msg}"),
            Self::InvalidUrl { field, reason } => write!(f, "{field}: {reason}"),
            Self::InvalidEnvName(field) => write!(
                f,
                "{field}: env must be the name of an environment variable (letters, digits and _), not its value"
            ),
            Self::Secret(field) => write!(
                f,
                "{field} must name one source: {{ env = \"NAME\" }}, {{ file = \"path\" }} or \
                 {{ command = \"...\" }}"
            ),
            Self::Empty(field) => write!(f, "{field} must not be empty"),
            Self::Zero(field) => write!(f, "{field} must be greater than zero"),
            Self::Duration(field) => write!(
                f,
                concat!("{} must be a duration such as ", crate::duration_syntax!()),
                field
            ),
            Self::TooLong { field, max } => {
                write!(f, "{field} must be at most {}", crate::duration::show(*max))
            }
            Self::Percent(field) => write!(f, "{field} must be between 1 and 100"),
            Self::UpgradeTarget(problem) => write!(f, "upgrade_check.targets: {problem}"),
            Self::Invalid(message) => f.write_str(message),
            Self::Route { route, problem } => {
                write!(f, "upstreams: {} {problem}", route.label())
            }
            Self::Header { name, error } => write!(f, "headers {name:?}: {error}"),
            Self::Upstream { id, error } => write!(f, "upstreams {id:?}: {error}"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Whether a URL's host is this machine (`localhost`, `127.0.0.1`, `[::1]`):
/// the only hosts plain http may reach without crossing a network.
pub fn is_loopback_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Whether `uri` is plain http to another machine, where whatever a request
/// carries (a token, a key, a login) crosses the network in the clear.
pub fn is_cleartext_remote(uri: &Uri) -> bool {
    uri.scheme_str() == Some("http") && !uri.host().is_some_and(is_loopback_host)
}

impl Config {
    /// Parses and validates a TOML document. Nothing in it is required: an
    /// empty one passes the caller's own login or key on to Anthropic and
    /// OpenAI.
    pub fn from_toml_str(source: &str) -> Result<Self, ConfigError> {
        toml::from_str(source)
            .map_err(|e| ConfigError::Parse(parse_error(source, e)))
            .and_then(validate::config)
    }
}

/// The line of `source` that `error` is about and the parser's message,
/// without the line's text or a string the message quotes.
fn parse_error(source: &str, mut error: toml::de::Error) -> String {
    let line = error
        .span()
        .and_then(|span| source.get(..span.start))
        .map(|before| before.matches('\n').count() + 1);
    // Without its input the error leaves out the line, and names the key.
    error.set_input(None);
    let text = error.to_string();
    let old = text
        .strip_prefix("unknown field `")
        .and_then(|rest| rest.split('`').next())
        .and_then(what_replaces);
    let quoted = text
        .split_once("string \"")
        .zip(text.rsplit_once("\", expected "));
    let text = match (old, quoted) {
        (Some(new), _) => new.to_owned(),
        (_, Some(((before, _), (_, expected)))) => format!("{before}string, expected {expected}"),
        _ => text,
    };
    let text = text.trim_end().replace('\n', " ");
    match line {
        Some(line) => format!("line {line}: {text}"),
        None => text,
    }
}

/// What to do about a setting that only Wye 0.2 had.
fn what_replaces(old: &str) -> Option<&'static str> {
    Some(match old {
        "forward_caller_credential" => {
            "`forward_caller_credential = true` is now `provider_key = \"caller\"`; an entry \
             without a base_url can go, since your own login or key goes through without it"
        }
        "audience" | "signing_keys" | "max_gateway_token_ttl" => {
            "tokens are no longer signed; delete audience, signing_keys and \
             max_gateway_token_ttl, and make a token with `wye token <name>`"
        }
        "cache_write_5m" => "`cache_write_5m` is now `cache_write`",
        "cache_write_1h" => "`cache_write_1h` is now `cache_write_long`",
        "cache_diagnostics" => "`[cache_diagnostics]` is gone; delete it",
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
