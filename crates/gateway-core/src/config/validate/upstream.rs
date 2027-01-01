//! `[[upstreams]]` and the routes they make: each entry serves the API its
//! provider speaks, Anthropic Messages or OpenAI Responses and Chat
//! Completions.

use std::collections::BTreeMap;

use http::{HeaderMap, HeaderName, HeaderValue};
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Unexpected, Visitor, value::MapAccessDeserializer},
};

use super::*;
use crate::{
    config::{
        secret::NEXT_OWN_KEY,
        upstream::{aws_service, is_googles},
    },
    route::{MAX_UPSTREAMS, MAX_WEIGHT, share_a_model},
};

/// One `[[upstreams]]` entry.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct RawUpstream {
    id: Option<String>,
    provider: Option<String>,
    models: Option<Vec<String>>,
    model_prefix: Option<String>,
    weight: Option<u32>,
    #[serde(default)]
    standby: bool,
    workspace_id: Option<String>,
    base_url: Option<String>,
    provider_key: Option<RawProviderKey>,
    #[serde(default)]
    headers: BTreeMap<String, RawHeader>,
    ca_file: Option<PathBuf>,
    connect_timeout: Option<String>,
    response_header_timeout: Option<String>,
    stream_idle_timeout: Option<String>,
    http_version: Option<String>,
}

/// Whose key a request gets: `"caller"`, or a secret's source.
enum RawProviderKey {
    Caller,
    Secret(RawSecret),
}

impl<'de> Deserialize<'de> for RawProviderKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Source;
        impl<'de> Visitor<'de> for Source {
            type Value = RawProviderKey;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "{ env = \"NAME\" }, { file = \"path\" }, { command = \"...\" } or \"caller\"",
                )
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                if value == "caller" {
                    return Ok(RawProviderKey::Caller);
                }
                // It may be the key itself, which no message repeats.
                Err(E::invalid_type(Unexpected::Other("string"), &self))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                RawSecret::deserialize(MapAccessDeserializer::new(map)).map(RawProviderKey::Secret)
            }
        }
        deserializer.deserialize_any(Source)
    }
}

/// What a header says, or the source of what it says.
#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "a header's value is \"text\", { env = \"NAME\" }, { file = \"path\" } or \
                 { command = \"...\" }"
)]
enum RawHeader {
    Plain(String),
    Secret(RawSecret),
}

/// The most headers that an entry can add.
const MAX_HEADERS: usize = 16;

/// Headers that belong to a single request, as [`HOP_BY_HOP`] does to a
/// connection: one value from the config would be wrong for some, or for all.
const PER_REQUEST: [&str; 8] = [
    "accept-encoding",
    "anthropic-beta",
    "anthropic-version",
    "content-encoding",
    "content-length",
    "content-type",
    "host",
    "openai-beta",
];

/// The `headers` of an entry.
fn validate_headers(
    raw: BTreeMap<String, RawHeader>,
) -> Result<HeaderMap<HeaderText>, ConfigError> {
    if raw.len() > MAX_HEADERS {
        return Err(ConfigError::Invalid(
            "headers: an upstream takes at most 16",
        ));
    }
    let mut headers = HeaderMap::with_capacity(raw.len());
    for (written, value) in raw {
        let located = |error| ConfigError::Header {
            name: written.clone(),
            error: Box::new(error),
        };
        let (name, text) = validate_header(&written, value).map_err(located)?;
        if headers.insert(name, text).is_some() {
            return Err(located(ConfigError::Invalid(
                "it's there twice, since upper and lower case are the same in a header's name",
            )));
        }
    }
    Ok(headers)
}

/// The header that the config calls `written`, and its value.
fn validate_header(
    written: &str,
    value: RawHeader,
) -> Result<(HeaderName, HeaderText), ConfigError> {
    let name: HeaderName = written
        .parse()
        .map_err(|_| ConfigError::Invalid("HTTP doesn't allow this name"))?;
    if HOP_BY_HOP.contains(&name) || PER_REQUEST.contains(&name.as_str()) {
        return Err(ConfigError::Invalid(
            "it belongs to a single request or connection, so the config can't set it",
        ));
    }
    let text = match value {
        RawHeader::Plain(text) => {
            let mut value = HeaderValue::from_str(&text).map_err(|_| {
                ConfigError::Invalid("the value has a line break or another control character")
            })?;
            // Someone may have put a token here all the same.
            value.set_sensitive(true);
            HeaderText::Plain(value)
        }
        RawHeader::Secret(secret) => HeaderText::Secret(validate_secret(secret, "value")?),
    };
    Ok((name, text))
}

/// The routes `[[upstreams]]` make: each entry in the route of its
/// provider, in config order. Without an entry, Anthropic and OpenAI serve
/// their own APIs, unless callers have gateway tokens (`authenticated`, from
/// `[auth]`) rather than a login or key of their own.
pub(super) fn validate_routes(
    mut raw: Vec<RawUpstream>,
    authenticated: bool,
) -> Result<Routes, ConfigError> {
    if raw.is_empty() {
        if authenticated {
            return Err(ConfigError::Invalid(
                "with [auth], list each provider that the gateway has a key for: \
                 [[upstreams]], with provider = \"anthropic\" or another",
            ));
        }
        raw = [Provider::Anthropic, Provider::OpenAi]
            .map(|provider| RawUpstream {
                provider: Some(provider.as_str().to_owned()),
                ..RawUpstream::default()
            })
            .into();
    }
    let providers = raw
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let error = match entry.provider.as_deref().map(Provider::parse) {
                Some(Some(provider)) => return Ok(provider),
                Some(None) => {
                    "provider must be \"anthropic\", \"claude-platform-aws\", \"bedrock\", \
                     \"vertex\" or \"openai\"; another service that speaks the API of Anthropic \
                     or OpenAI is \"anthropic\" or \"openai\" with a base_url"
                }
                // The entries `wye init` of 0.2 wrote have none.
                None => {
                    "set provider to \"anthropic\", \"claude-platform-aws\", \"bedrock\", \
                     \"vertex\" or \"openai\" (an entry without one was \"anthropic\" until Wye \
                     0.2)"
                }
            };
            // Named by its id, which without one is its provider's name, or
            // by its place.
            let id = entry.id.as_ref().or(entry.provider.as_ref());
            Err(ConfigError::Upstream {
                id: id.cloned().unwrap_or_else(|| format!("#{}", i + 1)),
                error: Box::new(ConfigError::Invalid(error)),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    for route in RouteId::ALL {
        let entries = || {
            raw.iter()
                .zip(&providers)
                .filter(move |(_, p)| p.route() == route)
                .map(|(entry, _)| entry)
        };
        let problem = |problem| ConfigError::Route { route, problem };
        if entries().count() > MAX_UPSTREAMS {
            return Err(problem("takes at most 16 upstreams"));
        }
        if entries().next().is_some() && entries().all(|entry| entry.standby) {
            return Err(problem(
                "needs an upstream that is not standby: standbys take only failover",
            ));
        }
    }
    let mut upstreams: Vec<Upstream> = Vec::with_capacity(raw.len());
    for (entry, provider) in raw.into_iter().zip(providers.iter().copied()) {
        let id = entry
            .id
            .clone()
            .unwrap_or_else(|| provider.as_str().to_owned());
        let in_entry = |error| ConfigError::Upstream {
            id: id.clone(),
            error: Box::new(error),
        };
        if !is_upstream_id(&id) {
            return Err(in_entry(ConfigError::Invalid(
                "id must be 1-64 letters, digits, '.', '_', or '-'",
            )));
        }
        // Ids name an upstream in usage records and price entries, across
        // routes.
        if upstreams.iter().any(|u| *u.id == *id) {
            return Err(in_entry(ConfigError::Invalid(
                "two entries have this id: give each its own (without one, an entry has its \
                 provider's name)",
            )));
        }
        upstreams.push(validate_upstream(entry, provider, &id, authenticated).map_err(in_entry)?);
    }
    // A caller has one credential for an API. It goes to one provider,
    // whatever the model, and no request that has it moves to another.
    let forwards = |u: &Upstream| u.provider_key == ProviderKey::ForwardCaller;
    for upstream in upstreams.iter().filter(|u| forwards(u)) {
        for other in &upstreams {
            if other.id == upstream.id || other.provider.route() != upstream.provider.route() {
                continue;
            }
            let problem = if forwards(other) {
                "only one entry for an API can send the caller's login or key: give the \
                 others a provider_key of their own"
            } else if share_a_model(upstream, other) {
                "an entry that sends the caller's login or key can't share a model with the \
                 others for its API: give them models of their own, or give each a \
                 provider_key of its own"
            } else {
                continue;
            };
            return Err(ConfigError::Upstream {
                id: upstream.id.to_string(),
                error: Box::new(ConfigError::Invalid(problem)),
            });
        }
    }
    let (anthropic, openai): (Vec<_>, Vec<_>) = upstreams
        .into_iter()
        .partition(|u| u.provider.route() == RouteId::Anthropic);
    let route = |upstreams: Vec<Upstream>| (!upstreams.is_empty()).then(|| Route::new(upstreams));
    Ok(Routes {
        anthropic: route(anthropic),
        openai: route(openai),
    })
}

/// The id of a workspace (`wrkspc_01AbCd...`), or on Bedrock of a project
/// (`proj_5d5yk...`): sent as a header.
fn is_workspace_id(id: &str) -> bool {
    let rest = id.strip_prefix("wrkspc_").or(id.strip_prefix("proj_"));
    rest.is_some_and(|rest| {
        (1..=64).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// Why an entry for Vertex AI needs another `base_url`, or one at all.
const VERTEX_URL: &str = "set base_url: a Vertex AI URL ends in its project and location, such as \
                          https://aiplatform.googleapis.com/v1/projects/my-project/locations/global";

/// Whether `path` ends in a project and a location of Google's.
fn names_location(path: &str) -> bool {
    let mut end = path.rsplit('/');
    let mut value_of = |name| end.next().is_some_and(|v| !v.is_empty()) && end.next() == Some(name);
    value_of("locations") && value_of("projects")
}

/// Ids appear in telemetry attributes: short, printable, no separators.
fn is_upstream_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The upstream `id`, from one `[[upstreams]]` entry of `provider`.
fn validate_upstream(
    raw: RawUpstream,
    provider: Provider,
    id: &str,
    authenticated: bool,
) -> Result<Upstream, ConfigError> {
    let workspace_id = match (provider, raw.workspace_id) {
        (Provider::ClaudePlatformAws, None) => {
            return Err(ConfigError::Invalid(
                "claude-platform-aws needs workspace_id: every request names its workspace",
            ));
        }
        (_, None) => None,
        (Provider::OpenAi, Some(_)) => {
            return Err(ConfigError::Invalid(
                "workspace_id is for Anthropic's API: an OpenAI key has its own project",
            ));
        }
        (Provider::Vertex, Some(_)) => {
            return Err(ConfigError::Invalid(
                "workspace_id is not for Vertex AI: its base_url names the project",
            ));
        }
        (_, Some(ws)) if is_workspace_id(&ws) => Some(ws.into()),
        (_, Some(_)) => {
            return Err(ConfigError::Invalid(
                "workspace_id must be wrkspc_, or proj_ for a project of Bedrock's, followed by \
                 letters and digits",
            ));
        }
    };
    let models = match raw.models {
        None => None,
        Some(list) if list.is_empty() => {
            return Err(ConfigError::Invalid(
                "models must not be empty; without it an entry serves the models no other lists",
            ));
        }
        Some(list) => Some(
            list.iter()
                .map(|m| ModelPattern::parse(m))
                .collect::<Option<_>>()
                .ok_or(ConfigError::Invalid(
                    "models: a model is a name or a prefix ending in *",
                ))?,
        ),
    };
    let model_prefix = match raw.model_prefix.as_deref() {
        // It is spliced into the body's JSON string.
        Some(prefix) if !policy::is_model_name(prefix) => {
            return Err(ConfigError::Invalid(
                "model_prefix must be 1-256 bytes without * or escapes",
            ));
        }
        prefix => prefix.or(provider.default_model_prefix()),
    };
    let weight = match (raw.weight, raw.standby) {
        (None, _) => 1,
        (Some(_), true) => {
            return Err(ConfigError::Invalid(
                "weight does not apply to a standby: standbys take failover in config order",
            ));
        }
        (Some(w @ 1..=MAX_WEIGHT), false) => w,
        (Some(_), false) => {
            return Err(ConfigError::Invalid("weight must be between 1 and 1000"));
        }
    };
    let base_url = match (raw.base_url, provider.default_base_url()) {
        (Some(url), _) => url,
        (None, Some(url)) => url.to_owned(),
        (None, None) => {
            return Err(ConfigError::Invalid(match provider {
                Provider::Bedrock => {
                    "set base_url: a Bedrock URL names its region, such as \
                     https://bedrock-mantle.us-east-1.api.aws/anthropic"
                }
                Provider::Vertex => VERTEX_URL,
                _ => {
                    "set base_url: a Claude Platform on AWS URL names its region, such as \
                     https://aws-external-anthropic.us-west-2.api.aws"
                }
            }));
        }
    };
    let (scheme, authority, path) = parse_url("base_url", &base_url)?;
    // As each API's SDK reads it: Anthropic's adds the version to the address
    // it is given (one that has it already is fine), OpenAI's adds nothing.
    let path_prefix = match provider {
        Provider::Anthropic | Provider::ClaudePlatformAws | Provider::Bedrock => {
            format!("{}/v1", path.strip_suffix("/v1").unwrap_or(&path))
        }
        Provider::Vertex if names_location(&path) => path,
        Provider::Vertex => return Err(ConfigError::Invalid(VERTEX_URL)),
        Provider::OpenAi => path,
    };
    let googles_token = provider.takes_googles_token(authority.host());
    let provider_key = match raw.provider_key {
        Some(RawProviderKey::Secret(secret)) => {
            let mut secret = validate_secret(secret, "provider_key")?;
            if let Secret::Command { every, .. } = &mut secret
                && googles_token
            {
                every.get_or_insert(NEXT_OWN_KEY);
            }
            ProviderKey::Secret(secret)
        }
        Some(RawProviderKey::Caller) if authenticated => {
            return Err(ConfigError::Invalid(
                "provider_key can't be \"caller\" with [auth]: what callers send there is a \
                 gateway token",
            ));
        }
        Some(RawProviderKey::Caller) => ProviderKey::ForwardCaller,
        // Ollama and the like take requests without one.
        None if is_loopback_host(authority.host()) => ProviderKey::None,
        // In Google Cloud, the gateway's machine has an account of its own.
        None if googles_token && is_googles(authority.host()) => {
            ProviderKey::Secret(Secret::GoogleAccount)
        }
        // At AWS, it has a role.
        None if let Some((service, region)) = aws_service(authority.host()) => {
            ProviderKey::Secret(Secret::AwsRole {
                service,
                region: region.to_owned(),
            })
        }
        // At the provider's own address, the key that its SDK would send, or
        // the login or key that the caller has for it.
        None => match provider.own_key(&authority) {
            Some(name) if authenticated => ProviderKey::Secret(Secret::Env(name.to_owned())),
            Some(_) => ProviderKey::ForwardCaller,
            None if authenticated => {
                return Err(ConfigError::Invalid(
                    "set provider_key to { env = \"NAME\" } or { file = \"path\" }",
                ));
            }
            None => {
                return Err(ConfigError::Invalid(
                    "set provider_key to { env = \"NAME\" } or { file = \"path\" }, or to \
                     \"caller\" to send each caller's login or key to this base_url",
                ));
            }
        },
    };
    Ok(Upstream {
        id: id.into(),
        weight,
        standby: raw.standby,
        provider,
        models,
        model_prefix: model_prefix.map(|prefix| ModelPrefix::new(prefix, provider)),
        workspace_id,
        scheme,
        authority,
        path_prefix,
        provider_key,
        headers: validate_headers(raw.headers)?,
        ca_file: match raw.ca_file {
            Some(path) if path.as_os_str().is_empty() => {
                return Err(ConfigError::Empty("ca_file"));
            }
            path => path,
        },
        connect_timeout: running(
            raw.connect_timeout,
            DEFAULT_CONNECT_TIMEOUT,
            MAX_TIMER,
            "connect_timeout",
        )?,
        response_header_timeout: running(
            raw.response_header_timeout,
            DEFAULT_RESPONSE_HEADER_TIMEOUT,
            MAX_TIMER,
            "response_header_timeout",
        )?,
        http_version: match raw.http_version.as_deref() {
            None | Some("auto") => UpstreamHttpVersion::Auto,
            Some("1.1") => UpstreamHttpVersion::Http1,
            Some(_) => {
                return Err(ConfigError::Invalid(
                    "http_version must be \"auto\" or \"1.1\"",
                ));
            }
        },
        stream_idle_timeout: running(
            raw.stream_idle_timeout,
            DEFAULT_STREAM_IDLE_TIMEOUT,
            MAX_TIMER,
            "stream_idle_timeout",
        )?,
    })
}
