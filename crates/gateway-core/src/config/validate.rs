//! Raw TOML shapes and the validation that turns them into [`Config`] types.

use serde::Deserialize;

use super::*;
use crate::policy;

mod auth;
mod models;
mod upstream;

use auth::{RawAuth, validate_auth};
use models::{
    RawAlias, RawPricing, RawUpgradeCheck, validate_aliases, validate_pricing,
    validate_upgrade_check,
};
use upstream::{RawUpstream, validate_routes};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawConfig {
    #[serde(default)]
    server: RawServer,
    #[serde(default)]
    upstreams: Vec<RawUpstream>,
    auth: Option<RawAuth>,
    telemetry: Option<RawTelemetry>,
    discovery: Option<RawDiscovery>,
    #[serde(default)]
    aliases: Vec<RawAlias>,
    pricing: Option<RawPricing>,
    upgrade_check: Option<RawUpgradeCheck>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDiscovery {
    models: Vec<RawDiscoveredModel>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDiscoveredModel {
    id: String,
    display_name: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTelemetry {
    otlp_endpoint: Option<String>,
    otlp_headers: Option<RawSecret>,
    service_name: Option<String>,
    prometheus_listen: Option<String>,
}

/// A secret's source.
#[derive(Deserialize)]
#[serde(
    deny_unknown_fields,
    expecting = "{ env = \"NAME\" }, { file = \"path\" } or { command = \"...\" }"
)]
struct RawSecret {
    env: Option<String>,
    file: Option<PathBuf>,
    command: Option<String>,
    every: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawServer {
    listen: Option<String>,
    cert_file: Option<PathBuf>,
    key_file: Option<PathBuf>,
    max_request_body_bytes: Option<u64>,
    max_concurrent_requests: Option<usize>,
    drain_delay: Option<String>,
    shutdown_grace: Option<String>,
}

/// The config `raw` describes, every section validated and the sections
/// checked against each other.
pub(super) fn config(raw: RawConfig) -> Result<Config, ConfigError> {
    // The upstreams come first and `[auth]` last: an error about tokens asks for
    // `wye token`, which adds one only to a config without another mistake.
    let routes = validate_routes(raw.upstreams, raw.auth.is_some())?;
    let server = validate_server(raw.server, raw.auth.is_some())?;
    let telemetry = match raw.telemetry {
        Some(telemetry) => validate_telemetry(telemetry, server.listen)?,
        None => Telemetry::default(),
    };
    let discovery = raw.discovery.map(validate_discovery).transpose()?;
    let aliases = validate_aliases(raw.aliases)?;
    let pricing = raw.pricing.map(validate_pricing).transpose()?;
    // A price scoped to an upstream the config does not have would never apply.
    if let Some(pricing) = &pricing
        && pricing
            .entries
            .iter()
            .flat_map(|e| &e.upstreams)
            .any(|id| !routes.upstreams().any(|u| u.id == *id))
    {
        return Err(ConfigError::Invalid(
            "pricing.prices.upstreams: every id must name one of [[upstreams]]",
        ));
    }
    let upgrade_check = raw.upgrade_check.map(validate_upgrade_check).transpose()?;
    let auth = raw.auth.map(validate_auth).transpose()?;
    Ok(Config {
        server,
        routes,
        auth,
        telemetry,
        discovery,
        aliases,
        pricing,
        upgrade_check,
    })
}

fn validate_server(raw: RawServer, authenticated: bool) -> Result<Server, ConfigError> {
    let listen = match raw.listen {
        Some(text) => address(text, "server.listen")?,
        None => DEFAULT_LISTEN,
    };
    if !listen.ip().is_loopback() && !authenticated {
        return Err(ConfigError::NonLoopbackListen(listen));
    }
    let max_concurrent_requests = match raw.max_concurrent_requests {
        Some(0) => return Err(ConfigError::Zero("server.max_concurrent_requests")),
        value => value.unwrap_or(DEFAULT_MAX_CONCURRENT_REQUESTS),
    };
    Ok(Server {
        listen,
        certificate: validate_certificate(raw.cert_file, raw.key_file)?,
        max_request_body_bytes: nonzero(
            raw.max_request_body_bytes
                .unwrap_or(DEFAULT_MAX_REQUEST_BODY_BYTES),
            "server.max_request_body_bytes",
        )?,
        max_concurrent_requests,
        drain_delay: duration(
            raw.drain_delay,
            DEFAULT_DRAIN_DELAY,
            MAX_TIMER,
            "server.drain_delay",
        )?,
        // Zero is valid: cancel active streams immediately on shutdown.
        shutdown_grace: duration(
            raw.shutdown_grace,
            DEFAULT_SHUTDOWN_GRACE,
            MAX_TIMER,
            "server.shutdown_grace",
        )?,
    })
}

fn validate_certificate(
    cert_file: Option<PathBuf>,
    key_file: Option<PathBuf>,
) -> Result<Option<Certificate>, ConfigError> {
    let (cert_file, key_file) = match (cert_file, key_file) {
        (None, None) => return Ok(None),
        (Some(cert_file), Some(key_file)) => (cert_file, key_file),
        _ => {
            return Err(ConfigError::Invalid(
                "server: cert_file and key_file go together",
            ));
        }
    };
    for (path, field) in [
        (&cert_file, "server.cert_file"),
        (&key_file, "server.key_file"),
    ] {
        let path = path.as_os_str().as_encoded_bytes();
        if path.is_empty() {
            return Err(ConfigError::Empty(field));
        }
        // A message about the file would show it, and it may be the key.
        if path.contains(&b'\n') {
            return Err(ConfigError::Invalid(
                "server: cert_file and key_file are the paths of two files, not what is in them",
            ));
        }
    }
    Ok(Some(Certificate {
        cert_file,
        key_file,
    }))
}

/// The address to listen at that the setting `field` names.
fn address(text: String, field: &'static str) -> Result<SocketAddr, ConfigError> {
    text.parse()
        .map_err(|_| ConfigError::InvalidListen { field, text })
}

/// A secret named by exactly one source: a valid environment variable name,
/// a file path, or a command. `field` names it in errors.
fn validate_secret(raw: RawSecret, field: &'static str) -> Result<Secret, ConfigError> {
    if raw.every.is_some() && raw.command.is_none() {
        return Err(ConfigError::Invalid(
            "every goes with a command; a file is read again whenever it changes",
        ));
    }
    match (raw.env, raw.file, raw.command) {
        (Some(name), None, None) => env_name(name, field).map(Secret::Env),
        (None, Some(path), None) if path.as_os_str().is_empty() => Err(ConfigError::Empty(field)),
        (None, Some(path), None) => Ok(Secret::File(path)),
        (None, None, Some(line)) if line.trim().is_empty() => Err(ConfigError::Empty(field)),
        (None, None, Some(line)) => Ok(Secret::Command {
            line,
            every: match raw.every {
                None => None,
                some => Some(running(some, Duration::ZERO, Duration::MAX, "every")?),
            },
        }),
        _ => Err(ConfigError::Secret(field)),
    }
}

/// [`split_url`] of the setting `field`.
fn parse_url(field: &'static str, url: &str) -> Result<(Scheme, Authority, String), ConfigError> {
    split_url(url).map_err(|reason| ConfigError::InvalidUrl { field, reason })
}

/// An https URL, or an http one to a loopback host, without credentials or
/// a query: its scheme, host, and path without a trailing slash. Secrets
/// come from a [`Secret`], never from a URL in config, and what a
/// request carries (a key, OTLP headers, prompts) never crosses a network
/// in the clear.
fn split_url(url: &str) -> Result<(Scheme, Authority, String), &'static str> {
    let parts = url
        .parse::<Uri>()
        .map_err(|_| "not a valid URL")?
        .into_parts();
    let scheme = parts.scheme.ok_or("missing scheme")?;
    if scheme != Scheme::HTTP && scheme != Scheme::HTTPS {
        return Err("scheme must be http or https");
    }
    let authority = parts.authority.ok_or("missing host")?;
    if authority.as_str().contains('@') {
        return Err("credentials in the URL are not allowed");
    }
    // A port that isn't one reads as none, which would be 443.
    let port = authority.port_u16().filter(|port| *port != 0);
    if port.is_none() && authority.as_str() != authority.host() {
        return Err("the port must be 1 to 65535");
    }
    if scheme == Scheme::HTTP && !is_loopback_host(authority.host()) {
        return Err("plain http is allowed only for loopback hosts");
    }
    let path = match parts.path_and_query {
        Some(pq) if pq.query().is_some() => return Err("query strings are not allowed"),
        Some(pq) => pq.path().trim_end_matches('/').to_owned(),
        None => String::new(),
    };
    Ok((scheme, authority, path))
}

/// `[telemetry]` of a gateway that listens at `listen`.
fn validate_telemetry(raw: RawTelemetry, listen: SocketAddr) -> Result<Telemetry, ConfigError> {
    let otlp = match raw.otlp_endpoint {
        Some(endpoint) => Some(validate_otlp(
            &endpoint,
            raw.otlp_headers,
            raw.service_name,
        )?),
        None if raw.otlp_headers.is_some() || raw.service_name.is_some() => {
            return Err(ConfigError::Invalid(
                "telemetry: otlp_headers and service_name go with an otlp_endpoint",
            ));
        }
        None => None,
    };
    let prometheus_listen = raw
        .prometheus_listen
        .map(|text| address(text, "telemetry.prometheus_listen"))
        .transpose()?;
    // With port 0 the system picks a free one for each.
    if prometheus_listen == Some(listen) && listen.port() != 0 {
        return Err(ConfigError::Invalid(
            "telemetry.prometheus_listen must be another address than server.listen",
        ));
    }
    if otlp.is_none() && prometheus_listen.is_none() {
        return Err(ConfigError::Invalid(
            "telemetry: set otlp_endpoint or prometheus_listen, or leave out [telemetry]",
        ));
    }
    Ok(Telemetry {
        otlp,
        prometheus_listen,
    })
}

fn validate_otlp(
    endpoint: &str,
    headers: Option<RawSecret>,
    service_name: Option<String>,
) -> Result<Otlp, ConfigError> {
    const FIELD: &str = "telemetry.otlp_endpoint";
    let (scheme, authority, base) = parse_url(FIELD, endpoint)?;
    let signal_uri = |signal: &str| {
        Uri::builder()
            .scheme(scheme.clone())
            .authority(authority.clone())
            .path_and_query(format!("{base}/v1/{signal}"))
            .build()
            .map_err(|_| ConfigError::InvalidUrl {
                field: FIELD,
                reason: "not a valid URL",
            })
    };
    Ok(Otlp {
        logs_uri: signal_uri("logs")?,
        metrics_uri: signal_uri("metrics")?,
        traces_uri: signal_uri("traces")?,
        headers: headers
            .map(|raw| validate_secret(raw, "telemetry.otlp_headers"))
            .transpose()?,
        service_name: match service_name {
            Some(name) if name.is_empty() => {
                return Err(ConfigError::Empty("telemetry.service_name"));
            }
            name => name.unwrap_or_else(|| "wye".to_owned()),
        },
    })
}

fn validate_discovery(raw: RawDiscovery) -> Result<Discovery, ConfigError> {
    if raw.models.is_empty() {
        return Err(ConfigError::Invalid(
            "discovery.models must not be empty: list a model, or leave out [discovery]",
        ));
    }
    if raw.models.len() > MAX_DISCOVERY_MODELS {
        return Err(ConfigError::Invalid(
            "discovery.models: at most 1000 models",
        ));
    }
    let mut models: Vec<DiscoveredModel> = Vec::with_capacity(raw.models.len());
    for model in raw.models {
        // A listed id is a name clients send, so it must be one a model
        // permission can match exactly.
        if !policy::is_model_name(&model.id) {
            return Err(ConfigError::Invalid(
                "discovery.models: id must be a model name of 1-256 bytes without * or escapes",
            ));
        }
        if models.iter().any(|m| m.id == model.id) {
            return Err(ConfigError::Invalid("discovery.models: duplicate id"));
        }
        let too_long = |text: &Option<String>| {
            text.as_ref()
                .is_some_and(|t| t.len() > MAX_DISCOVERY_TEXT_BYTES)
        };
        if too_long(&model.display_name) || too_long(&model.description) {
            return Err(ConfigError::Invalid(
                "discovery.models: display_name and description are at most 1024 bytes",
            ));
        }
        models.push(DiscoveredModel {
            id: model.id,
            display_name: model.display_name,
            description: model.description,
        });
    }
    Ok(Discovery { models })
}

fn env_name(name: String, field: &'static str) -> Result<String, ConfigError> {
    let mut bytes = name.bytes();
    let valid = bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if valid {
        Ok(name)
    } else {
        Err(ConfigError::InvalidEnvName(field))
    }
}

fn nonzero(value: u64, field: &'static str) -> Result<u64, ConfigError> {
    if value == 0 {
        Err(ConfigError::Zero(field))
    } else {
        Ok(value)
    }
}

/// A sampling share of 1-100, by default [`DEFAULT_SAMPLE_PERCENT`].
fn sample_percent(value: Option<u8>, field: &'static str) -> Result<u8, ConfigError> {
    match value {
        None => Ok(DEFAULT_SAMPLE_PERCENT),
        Some(p @ 1..=100) => Ok(p),
        Some(_) => Err(ConfigError::Percent(field)),
    }
}

/// The longest timer, a day: longer ones are mistakes, and a timer adds its
/// duration to an `Instant`, which must not overflow.
const MAX_TIMER: Duration = Duration::from_secs(24 * 3600);

/// A duration as written, else `default`; at most `max`, zero allowed.
fn duration(
    raw: Option<String>,
    default: Duration,
    max: Duration,
    field: &'static str,
) -> Result<Duration, ConfigError> {
    let value = match raw {
        None => default,
        Some(text) => crate::duration::parse(&text).ok_or(ConfigError::Duration(field))?,
    };
    if value > max {
        return Err(ConfigError::TooLong { field, max });
    }
    Ok(value)
}

/// A duration that must run: more than zero, at most `max`.
fn running(
    raw: Option<String>,
    default: Duration,
    max: Duration,
    field: &'static str,
) -> Result<Duration, ConfigError> {
    match duration(raw, default, max, field)? {
        Duration::ZERO => Err(ConfigError::Zero(field)),
        value => Ok(value),
    }
}
