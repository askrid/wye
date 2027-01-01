//! `wye check`: whether a config works, before a gateway runs with it, and
//! what to change if it doesn't.
//!
//! Each secret it names is checked to be present (never printed) and closed
//! to other users, each file to parse, the gateway's certificate to be valid
//! today, each identity provider to publish its keys, and each provider and
//! the OTLP endpoint to answer over the network.
//! A provider gets one empty `POST` without a secret at the address of its
//! API, so DNS, TCP, TLS (with the configured extra roots), HTTP, and the path
//! are proven while no model runs and nothing is billed. With `--offline`,
//! only what a pull request can break is checked: no secret and no network is
//! needed. The policy tests next to the config run either way, and
//! `--against` lists what has changed since another config. Every check runs,
//! so one pass lists every problem.

use std::{path::Path, sync::Arc, time::Instant};

use gateway_core::{
    config::{Certificate, Config, HeaderText, KeySource, Provider, ProviderKey, Secret, Upstream},
    naming,
};
use http::{Request, StatusCode, Uri, request};

use super::{
    Env, Error, Exit,
    args::Parsed,
    emit,
    files::{Found, POLICY_TESTS_DIR},
    paint::{Paint, verdict},
    text::plural,
};
use crate::{
    fetch::{self, Fetcher},
    proxy::Proxy,
    startup::{
        UpstreamAuth, Validity, https, issuer_keys, open_to_others, otlp_headers, upstream_auth,
        upstream_header, upstream_roots, validity,
    },
    tls, utc,
};

mod compare;
mod policy_tests;

/// Which address a provider has.
const PROVIDERS_PAGE: &str = "https://askrid.github.io/wye/docs/providers/";

/// One finding: a line of the report, for a check that passed or failed.
type Check = Result<String, String>;

/// `wye check`: a line for each check, then what has changed since the
/// config that `--against` names. `Failed` when a check does, and `ActOn`
/// when a change widens access.
pub fn run(parsed: &Parsed<'_>, env: &impl Env) -> Result<Exit, Error> {
    let found = Found::new(parsed, env)?;
    let (config, dir) = (&found.config, found.dir());
    let mut checks = vec![Ok(found.shown(env))];
    if parsed.flag("offline") {
        let in_files = |keys: &KeySource| matches!(keys, KeySource::File(_));
        checks.extend(key_sets(config, dir, None, in_files));
    } else {
        let proxy = Proxy::from_env(env).unwrap_or_else(|why| {
            checks.push(Err(why));
            None
        });
        let proxy = proxy.as_ref();
        let certificate = config.server.certificate.as_ref();
        checks.extend(certificate.map(|files| certificate_of(files, dir, utc::now())));
        checks.extend(key_sets(config, dir, proxy, |_| true));
        checks.extend(services(config, dir, proxy)?);
    }
    let tests = dir.join(POLICY_TESTS_DIR);
    checks.extend(policy_tests::run(config, &tests, utc::now())?);
    let mut changes = None;
    if let Some(old) = parsed.value("against") {
        match compare::since(Path::new(old), &found) {
            Ok(comparison) => changes = Some((old, comparison)),
            Err(why) => checks.push(Err(why)),
        }
    }
    let (mut report, passed) = report(&checks);
    let mut widens = false;
    if let Some((old, changes)) = changes {
        report.push_str(&format!("\nSince {old}:\n{}", changes.report()));
        widens = changes.widens();
    }
    emit(&Paint::stdout().style(&report));
    Ok(match (passed, widens) {
        (false, _) => Exit::Failed,
        (true, true) => Exit::ActOn,
        (true, false) => Exit::Done,
    })
}

/// The checks as text, and whether all of them passed.
fn report(checks: &[Check]) -> (String, bool) {
    let mut out: String = checks
        .iter()
        .map(|check| match check {
            Ok(line) => verdict(true, line),
            Err(line) => verdict(false, line),
        })
        .collect();
    let all = plural(checks.len() as u64, "check", "checks");
    let failed = checks.iter().filter(|check| check.is_err()).count();
    out.push_str(&match failed {
        0 => format!("{all} passed\n"),
        _ => format!("{failed} of {all} failed\n"),
    });
    (out, failed == 0)
}

/// The gateway's certificate is valid at `now`, in Unix seconds, and its key
/// belongs to it and is closed to other users.
fn certificate_of(files: &Certificate, config_dir: &Path, now: u64) -> Check {
    https(files, config_dir).map_err(|e| e.to_string())?;
    if let Some(why) = open_to_others(&config_dir.join(&files.key_file)) {
        return Err(format!("server.key_file {why}"));
    }
    let Validity {
        begins,
        ends,
        known,
    } = tls::roots(&[])
        .and_then(|public| validity(files, config_dir, now, &public))
        .map_err(|e| e.to_string())?;
    let file = config_dir.join(&files.cert_file);
    if now < begins || now > ends {
        let when = if now < begins {
            format!("isn't valid before {}", utc::readable(begins))
        } else {
            format!("was valid until {}", utc::readable(ends))
        };
        return Err(format!("server.cert_file {} {when}", file.display()));
    }
    let callers = if known {
        ""
    } else {
        ", for programs that know its CA. If that is a public one, the file lacks the \
         certificates in between"
    };
    Ok(format!(
        "server: the certificate is valid until {}{callers}",
        utc::readable(ends)
    ))
}

/// The keys of each identity provider can be read, or at least of those that
/// are `wanted`.
fn key_sets(
    config: &Config,
    config_dir: &Path,
    proxy: Option<&Arc<Proxy>>,
    wanted: impl Fn(&KeySource) -> bool,
) -> Vec<Check> {
    let providers = config.auth.iter().flat_map(|auth| &auth.identity_providers);
    providers
        .filter(|provider| wanted(&provider.keys))
        .map(|provider| match issuer_keys(provider, config_dir, proxy) {
            Ok(_) => Ok(format!("auth: the keys of {} can be read", provider.issuer)),
            Err(why) => Err(why.to_string()),
        })
        .collect()
}

/// What the gateway needs from outside, its keys and the services it sends
/// to, through `proxy` where it leads. It isn't async, since reading a key can
/// take a request that blocks its thread, which a runtime's must not do.
fn services(
    config: &Config,
    config_dir: &Path,
    proxy: Option<&Arc<Proxy>>,
) -> Result<Vec<Check>, String> {
    let mut checks = Vec::new();
    for upstream in config.routes.upstreams() {
        let name = format!("upstream {}", upstream.id);
        checks.push(provider_key(&name, upstream, config_dir));
        checks.extend(secret_headers(&name, upstream, config_dir));
        checks.push(fetch::block_on(reachable(
            &name, upstream, config_dir, proxy,
        ))?);
    }
    if let Some(otlp) = &config.telemetry.otlp {
        if let Some(source) = &otlp.headers {
            checks.push(
                otlp_headers(source, config_dir)
                    .map_err(|e| e.to_string())
                    .and_then(|_| {
                        found(source, config_dir).map_err(|why| format!("otlp_headers {why}"))
                    })
                    .map(|found| format!("telemetry: OTLP headers {found}"))
                    .map_err(|e| format!("telemetry: {e}")),
            );
        }
        checks.push(fetch::block_on(collector(
            &otlp.logs_uri,
            config,
            config_dir,
            proxy,
        ))?);
    }
    Ok(checks)
}

/// The provider key is present, without printing it, and its file, if
/// any, closed to other users.
fn provider_key(name: &str, upstream: &Upstream, config_dir: &Path) -> Check {
    let auth = upstream_auth(upstream, config_dir).map_err(|e| format!("{name}: {e}"))?;
    let header = match auth.get() {
        UpstreamAuth::Bearer(_) => "Authorization: Bearer",
        _ => "x-api-key",
    };
    match &upstream.provider_key {
        ProviderKey::Secret(secret) => found(secret, config_dir)
            .map(|found| format!("{name}: provider key {found} (sent as {header})"))
            .map_err(|e| format!("{name}: provider_key {e}")),
        ProviderKey::ForwardCaller => Ok(format!(
            "{name}: forwards the caller's own credential (loopback only)"
        )),
        ProviderKey::None => Ok(format!("{name}: no key, for a provider on this machine")),
    }
}

/// Each secret among its `headers` is present, as for the provider key.
fn secret_headers(name: &str, upstream: &Upstream, config_dir: &Path) -> Vec<Check> {
    let mut checks = Vec::new();
    for (header, text) in &upstream.headers {
        if let HeaderText::Secret(source) = text {
            let value = upstream_header(text, config_dir).map_err(|e| e.to_string());
            checks.push(match value.and_then(|_| found(source, config_dir)) {
                Ok(found) => Ok(format!("{name}: header {header} {found}")),
                Err(why) => Err(format!("{name}: header {header}: {why}")),
            });
        }
    }
    checks
}

/// Where a secret that resolved was found, without its value; an error
/// when its file is open to other users.
fn found(secret: &Secret, config_dir: &Path) -> Result<String, String> {
    match secret {
        Secret::Env(name) => Ok(format!("${name} set")),
        Secret::File(path) => match open_to_others(&config_dir.join(path)) {
            Some(why) => Err(why),
            None => Ok(format!("{} read", path.display())),
        },
        _ => Ok(format!("from {secret}")),
    }
}

/// The upstream answers where requests go, trusting its extra roots: at a
/// path it doesn't have it answers 404, and otherwise with whatever it says
/// to an empty request without a key. A gateway in front of it may need its
/// `headers` to know the way, so it gets those that aren't secret.
async fn reachable(
    name: &str,
    upstream: &Upstream,
    config_dir: &Path,
    proxy: Option<&Arc<Proxy>>,
) -> Check {
    let named = |e: String| format!("{name}: {e}");
    let roots = upstream_roots(upstream, config_dir).map_err(|e| named(e.to_string()))?;
    let fetcher = Fetcher::new(&roots, proxy.cloned()).map_err(named)?;
    let paths: &[&str] = match upstream.provider {
        Provider::Anthropic | Provider::ClaudePlatformAws | Provider::Bedrock => &["/messages"],
        Provider::Vertex => &[naming::VERTEX_COUNT],
        // Some services have only one of the two.
        Provider::OpenAi => &["/chat/completions", "/responses"],
    };
    let mut url = String::new();
    for path in paths {
        url = format!("{}{path}", upstream.api_url());
        let uri: Uri = url.parse().map_err(|e| format!("{name}: {url}: {e}"))?;
        let mut request = Request::post(uri);
        for (header, text) in &upstream.headers {
            if let HeaderText::Plain(value) = text {
                request = request.header(header, value);
            }
        }
        let (status, reached) = answer(&fetcher, request).await.map_err(named)?;
        if status != StatusCode::NOT_FOUND {
            return Ok(format!(
                "{name}: {reached} (answered {}; any status but 404 will do)",
                status.as_u16()
            ));
        }
    }
    Err(format!(
        "{name}: {url} answered 404: base_url must be the address the provider gives for \
         its SDK, see {PROVIDERS_PAGE}"
    ))
}

/// The OTLP endpoint answers HTTP; any status will do. As for the export, it
/// may have a certificate from any upstream's `ca_file`.
async fn collector(
    uri: &Uri,
    config: &Config,
    config_dir: &Path,
    proxy: Option<&Arc<Proxy>>,
) -> Check {
    let named = |e: String| format!("telemetry: {e}");
    // A file that can't be read is its upstream's problem.
    let upstreams = config.routes.upstreams();
    let roots: Vec<_> = upstreams
        .filter_map(|upstream| upstream_roots(upstream, config_dir).ok())
        .flatten()
        .collect();
    let fetcher = Fetcher::new(&roots, proxy.cloned()).map_err(named)?;
    let (status, reached) = answer(&fetcher, Request::head(uri)).await.map_err(named)?;
    Ok(format!(
        "telemetry: {reached} (HEAD answered {}; any status will do)",
        status.as_u16()
    ))
}

/// The status that `request` gets, and how its address was reached.
async fn answer(
    fetcher: &Fetcher,
    request: request::Builder,
) -> Result<(StatusCode, String), String> {
    let started = Instant::now();
    let uri = request.uri_ref().cloned().unwrap_or_default();
    let answer = fetcher
        .fetch(request)
        .await
        .map_err(|why| format!("{uri} unreachable: {why}"))?;
    let ms = started.elapsed().as_millis();
    let through = fetcher.proxy_to(&uri);
    let through = through.map_or(String::new(), |proxy| format!(" through {proxy}"));
    Ok((
        answer.status(),
        format!("{uri} reachable in {ms} ms{through}"),
    ))
}

#[cfg(test)]
mod tests;
