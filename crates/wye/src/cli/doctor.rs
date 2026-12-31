//! `wye doctor --config <path>`: checks what a configuration needs before
//! `wye serve` runs it, and says what to change.
//!
//! Each referenced secret is checked to be present (never printed), each
//! secret file, and the signing key if this machine has one, to be closed
//! to other users, each file to parse, and each upstream and the OTLP
//! endpoint to answer over the network. An upstream gets one empty `POST`
//! without a key at the address of its API, so DNS, TCP, TLS (with the
//! configured extra roots), HTTP, and the path are proven while no model
//! runs and nothing is billed. Every check runs, so one pass lists every
//! problem.

use std::{path::Path, time::Instant};

use gateway_core::{
    config::{Config, ProviderKey, Secret, Upstream},
    route::RouteId,
};
use http::{Method, StatusCode, Uri};

use super::{
    Env, Error, Exit,
    args::Parsed,
    files::{self, SIGNING_KEY_FILE},
    paint::verdict,
    probe::Checker,
};
use crate::startup::{
    open_to_others, otlp_headers, prompt_key, upstream_auth, upstream_roots, verifier,
};

/// Which address a provider has.
const PROVIDERS_PAGE: &str = "https://askrid.github.io/wye/docs/providers/";

/// One finding: a line of the report, for a check that passed or failed.
type Check = Result<String, String>;

/// `wye doctor`: every check of the config, printed under it; `Failed`
/// when one fails.
pub fn run(parsed: &Parsed<'_>, env: &impl Env) -> Result<Exit, Error> {
    let (path, config) = files::load_config(parsed, env)?;
    // The key `wye token issue` signs with by default, if this machine has
    // one.
    let signing_key = files::home(env)
        .map(|home| home.join(SIGNING_KEY_FILE))
        .filter(|key| key.exists());
    let (report, ok) = super::current_thread()
        .map_err(|e| e.to_string())?
        .block_on(doctor(
            &config,
            files::config_dir(&path),
            signing_key.as_deref(),
        ));
    Ok(super::checked(&super::about(&path, env, &report), ok))
}

/// Runs every check of `config` (read from `config_dir`), and of the
/// `signing_key` file this machine holds, if any; the report and whether
/// all passed.
pub async fn doctor(
    config: &Config,
    config_dir: &Path,
    signing_key: Option<&Path>,
) -> (String, bool) {
    let mut checks = Vec::new();
    for upstream in config.routes.upstreams() {
        let name = format!("upstream {}", upstream.id);
        checks.push(provider_key(&name, upstream, config_dir));
        checks.push(reachable(&name, upstream, config_dir).await);
    }
    if let Some(auth) = &config.auth {
        match verifier(config, config_dir) {
            Ok(_) if auth.identity_providers.is_empty() => {}
            Ok(_) => checks.push(Ok("auth: identity providers' key sets read".to_owned())),
            Err(e) => checks.push(Err(format!("auth: {e}"))),
        }
    }
    if let Some(diagnostics) = &config.cache_diagnostics {
        let source = &diagnostics.hash_key;
        checks.push(
            prompt_key(source, config_dir)
                .map_err(|e| e.to_string())
                .and_then(|_| found(source, config_dir).map_err(|why| format!("hash_key {why}")))
                .map(|found| format!("cache_diagnostics: hash key {found}"))
                .map_err(|e| format!("cache_diagnostics: {e}")),
        );
    }
    // It signs gateway tokens: anyone who can read it can mint one.
    checks.extend(
        signing_key
            .and_then(open_to_others)
            .map(|why| Err(format!("signing key {why}"))),
    );
    if let Some(telemetry) = &config.telemetry {
        if let Some(source) = &telemetry.otlp_headers {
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
        checks.push(collector(&telemetry.otlp_logs_uri, config, config_dir).await);
    }
    let problems = checks.iter().filter(|c| c.is_err()).count();
    let mut report = String::new();
    for check in &checks {
        report.push_str(&match check {
            Ok(line) => verdict(true, line),
            Err(line) => verdict(false, line),
        });
    }
    report.push_str(&match problems {
        0 => "no problems found\n".to_owned(),
        n => format!("{}\n", super::text::plural(n as u64, "problem", "problems")),
    });
    (report, problems == 0)
}

/// The provider key is present, without printing it, and its file, if
/// any, closed to other users.
fn provider_key(name: &str, upstream: &Upstream, config_dir: &Path) -> Check {
    let header = upstream.provider.key_header();
    upstream_auth(upstream, config_dir).map_err(|e| format!("{name}: {e}"))?;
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

/// Where a secret that resolved was found, without its value; an error
/// when its file is open to other users.
fn found(secret: &Secret, config_dir: &Path) -> Result<String, String> {
    match secret {
        Secret::Env(name) => Ok(format!("${name} set")),
        Secret::File(path) => match open_to_others(&config_dir.join(path)) {
            Some(why) => Err(why),
            None => Ok(format!("{} read", path.display())),
        },
    }
}

/// The upstream answers where requests go, trusting its extra roots: at a
/// path it doesn't have it answers 404, and otherwise with whatever it says
/// to an empty request without a key.
async fn reachable(name: &str, upstream: &Upstream, config_dir: &Path) -> Check {
    let named = |e: String| format!("{name}: {e}");
    let roots = upstream_roots(upstream, config_dir).map_err(|e| named(e.to_string()))?;
    let checker = Checker::new(&roots).map_err(named)?;
    // Some services have only one of the OpenAI API's endpoints.
    let paths: &[&str] = match upstream.provider.route() {
        RouteId::Anthropic => &["/messages"],
        RouteId::OpenAi => &["/chat/completions", "/responses"],
    };
    let mut url = String::new();
    for path in paths {
        url = format!("{}{path}", upstream.api_url());
        let uri = url.parse().map_err(|e| format!("{name}: {url}: {e}"))?;
        let (status, ms) = answer(&checker, Method::POST, uri).await.map_err(named)?;
        if status != StatusCode::NOT_FOUND {
            return Ok(format!(
                "{name}: {url} reachable in {ms} ms (answered {}; any status but 404 will do)",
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
async fn collector(uri: &Uri, config: &Config, config_dir: &Path) -> Check {
    let named = |e: String| format!("telemetry: {e}");
    // A file that can't be read is its upstream's problem.
    let upstreams = config.routes.upstreams();
    let roots: Vec<_> = upstreams
        .filter_map(|upstream| upstream_roots(upstream, config_dir).ok())
        .flatten()
        .collect();
    let checker = Checker::new(&roots).map_err(named)?;
    let (status, ms) = answer(&checker, Method::HEAD, uri.clone())
        .await
        .map_err(named)?;
    Ok(format!(
        "telemetry: {uri} reachable in {ms} ms (HEAD answered {}; any status will do)",
        status.as_u16()
    ))
}

/// The status of `method uri`, and after how many milliseconds it came.
async fn answer(checker: &Checker, method: Method, uri: Uri) -> Result<(StatusCode, u128), String> {
    let started = Instant::now();
    match checker.ask(method, uri.clone()).await {
        Ok(answer) => Ok((answer.status(), started.elapsed().as_millis())),
        Err(why) => Err(format!("{uri} unreachable: {why}")),
    }
}

#[cfg(test)]
mod tests;
