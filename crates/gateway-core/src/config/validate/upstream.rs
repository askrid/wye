//! `[[upstreams]]` and the routes they make: each entry serves the API its
//! provider speaks, Anthropic Messages or OpenAI Responses and Chat
//! Completions.

use serde::Deserialize;

use super::*;
use crate::route::{MAX_UPSTREAMS, MAX_WEIGHT, share_a_model};

/// One `[[upstreams]]` entry.
#[derive(Deserialize)]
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
    provider_key: Option<RawSecret>,
    #[serde(default)]
    forward_caller_credential: bool,
    ca_file: Option<PathBuf>,
    connect_timeout: Option<String>,
    response_header_timeout: Option<String>,
    stream_idle_timeout: Option<String>,
    http_version: Option<String>,
}

/// The routes `[[upstreams]]` make: each entry in the route of its
/// provider, in config order; at least one entry.
pub(super) fn validate_routes(raw: Vec<RawUpstream>) -> Result<Routes, ConfigError> {
    if raw.is_empty() {
        return Err(ConfigError::Invalid(
            "add an [[upstreams]] entry with its provider, which decides the API it serves",
        ));
    }
    let providers = raw
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let error = match entry.provider.as_deref().map(Provider::parse) {
                Some(Some(provider)) => return Ok(provider),
                Some(None) => {
                    "provider must be \"anthropic\", \"claude-platform-aws\", \"bedrock\" or \
                     \"openai\"; another service that speaks the API of Anthropic or OpenAI \
                     is \"anthropic\" or \"openai\" with a base_url"
                }
                // The entries `wye init` of 0.2 wrote have none.
                None => {
                    "set provider to \"anthropic\", \"claude-platform-aws\", \"bedrock\" or \
                     \"openai\" (an entry without one was \"anthropic\" until Wye 0.2)"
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
        upstreams.push(validate_upstream(entry, provider, &id).map_err(in_entry)?);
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
                "only one entry for an API can have forward_caller_credential"
            } else if share_a_model(upstream, other) {
                "an entry with forward_caller_credential can't share a model with the others \
                 for its API: give them models of their own, or give each a provider_key"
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
    let path_prefix = match provider.route() {
        RouteId::Anthropic => format!("{}/v1", path.strip_suffix("/v1").unwrap_or(&path)),
        RouteId::OpenAi => path,
    };
    let provider_key = match (raw.provider_key, raw.forward_caller_credential) {
        (Some(secret), false) => ProviderKey::Secret(validate_secret(secret, "provider_key")?),
        (None, true) => ProviderKey::ForwardCaller,
        // Ollama and the like take requests without one.
        (None, false) if is_loopback_host(authority.host()) => ProviderKey::None,
        (None, false) => {
            return Err(ConfigError::Invalid(
                "set provider_key = { env = \"NAME\" } or { file = \"path\" }, or \
                 forward_caller_credential = true",
            ));
        }
        (Some(_), true) => {
            return Err(ConfigError::Invalid(
                "set provider_key or forward_caller_credential, not both",
            ));
        }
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
