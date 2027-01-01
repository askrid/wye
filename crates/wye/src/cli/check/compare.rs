//! What a config change does to access, for review and CI: `wye check
//! --against` compares two configs and lists every setting that differs. A
//! change that lets anyone do more, or sends requests or records to an
//! address that got none before, widens access and makes the command exit
//! with 3, so a second review can be required.
//!
//! Model patterns compare by coverage: `claude-*` covers `claude-opus-*`
//! and `claude-opus-5-5`, so narrowing a list never reads as widening.

use std::{cmp::Ordering, fmt::Debug, path::Path};

use gateway_core::{
    config::{
        Auth, Certificate, Config, IdentityProvider, KeySource, ProviderKey, Routes, Server, Token,
        Upstream, UpstreamHttpVersion,
    },
    duration::show,
    policy::ModelPattern,
    route::{Route, RouteId},
};

use crate::{
    StartupError,
    cli::{
        files::{self, Found},
        paint::{NARROWS, NOT_WIDENED, WIDENED, WIDENS},
        text::model_list,
    },
    startup::keys_in,
    utc::readable,
};

use Effect::{Changes, Narrows, Widens};

/// What a change does to access; the report lists its lines in this
/// order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Effect {
    Widens,
    Narrows,
    /// Anything else, for a reviewer to see.
    Changes,
}

/// The comparison, line by line.
#[derive(Debug, Default)]
pub struct Comparison {
    lines: Vec<(Effect, String)>,
}

impl Comparison {
    /// Adds a change that widens access.
    fn widen(&mut self, line: impl Into<String>) {
        self.lines.push((Widens, line.into()));
    }

    /// Adds a change that narrows access.
    fn narrow(&mut self, line: impl Into<String>) {
        self.lines.push((Narrows, line.into()));
    }

    /// Adds a change that does neither.
    fn change(&mut self, line: impl Into<String>) {
        self.lines.push((Changes, line.into()));
    }

    /// Adds the settings under `at` that differ.
    fn settings<const N: usize>(&mut self, at: &str, old: Settings<N>, new: Settings<N>) {
        for ((name, from), (_, to)) in old.into_iter().zip(new) {
            if from != to {
                self.change(format!("{at}{name}: {from} -> {to}"));
            }
        }
    }

    /// Adds a section's name if it differs, which its `Debug` text shows for
    /// every field.
    fn section(&mut self, name: &str, old: &impl Debug, new: &impl Debug) {
        if format!("{old:?}") != format!("{new:?}") {
            self.change(name);
        }
    }

    /// How many changes widen access.
    fn widened(&self) -> usize {
        self.lines.iter().filter(|(e, _)| *e == Widens).count()
    }

    /// Whether any change widens access.
    pub fn widens(&self) -> bool {
        self.widened() > 0
    }

    /// The comparison as text: what widens access, what narrows it, and
    /// what only changes, each in the order found, then the verdict.
    pub fn report(&self) -> String {
        let mut lines: Vec<_> = self.lines.iter().collect();
        lines.sort_by_key(|(effect, _)| *effect);
        let mut out = String::new();
        for (effect, line) in lines {
            let label = match effect {
                Widens => WIDENS,
                Narrows => NARROWS,
                Changes => "changes:",
            };
            out.push_str(&format!("{label} {line}\n"));
        }
        out.push_str(&match self.widened() {
            0 => format!("{NOT_WIDENED}\n"),
            n => format!("{WIDENED} ({n})\n"),
        });
        out
    }

    /// Adds what the key files of identity providers change, each read
    /// relative to its config's directory: a key newly trusted widens. Which
    /// keys a provider publishes is up to the provider.
    fn key_sets(
        &mut self,
        old: &Config,
        old_dir: &Path,
        new: &Config,
        new_dir: &Path,
    ) -> Result<(), StartupError> {
        let (Some(old), Some(new)) = (&old.auth, &new.auth) else {
            return Ok(());
        };
        for issuer in &new.identity_providers {
            // A new identity provider is reported with its config.
            let Some(before) = same(&old.identity_providers, issuer) else {
                continue;
            };
            let (KeySource::File(was), KeySource::File(now)) = (&before.keys, &issuer.keys) else {
                continue;
            };
            let was = keys_in(was, old_dir, before.algorithm)?;
            let now = keys_in(now, new_dir, issuer.algorithm)?;
            let name = &issuer.issuer;
            for kid in now.added_since(&was) {
                self.widen(format!(
                    "[[auth.identity_providers]] {name}: key {kid} newly trusted"
                ));
            }
            for kid in was.added_since(&now) {
                self.narrow(format!(
                    "[[auth.identity_providers]] {name}: key {kid} no longer trusted"
                ));
            }
        }
        Ok(())
    }
}

/// What has changed since the config at `old`, the identity providers' key
/// sets included.
pub fn since(old: &Path, new: &Found) -> Result<Comparison, String> {
    let before = files::load(old)?;
    let mut changes = compare(&before, &new.config);
    changes
        .key_sets(&before, files::config_dir(old), &new.config, new.dir())
        .map_err(|e| e.to_string())?;
    Ok(changes)
}

/// Settings by their names in config, and their values as text.
type Settings<const N: usize> = [(&'static str, String); N];

/// Compares `old` with `new`; [`Comparison::key_sets`] adds the key sets.
fn compare(old: &Config, new: &Config) -> Comparison {
    // No `..` in this pattern and those of `limits` and `settings`: a new
    // setting doesn't compile until it is compared too.
    let Config {
        server,
        routes,
        auth: new_auth,
        telemetry,
        discovery,
        aliases,
        pricing,
        upgrade_check,
    } = new;
    let mut diff = Comparison::default();
    let (from, to) = (old.server.listen, server.listen);
    if from.ip().is_loopback() && !to.ip().is_loopback() {
        diff.widen(format!(
            "server.listen: {from} -> {to}, reachable beyond this machine"
        ));
    } else if to.ip().is_unspecified() && !from.ip().is_unspecified() {
        diff.widen(format!("server.listen: {from} -> {to}, on every interface"));
    } else if to.ip().is_loopback() && !from.ip().is_loopback() {
        diff.narrow(format!(
            "server.listen: {from} -> {to}, on this machine only"
        ));
    } else if from != to {
        diff.change(format!("server.listen: {from} -> {to}"));
    }
    match (&old.server.certificate, &server.certificate) {
        (Some(_), None) => {
            diff.widen("server.cert_file removed: other machines may use plain HTTP")
        }
        (None, Some(_)) => diff.narrow("server.cert_file added: other machines need HTTPS"),
        (Some(from), Some(to)) => diff.settings("server.", files(from), files(to)),
        (None, None) => {}
    }
    diff.settings("server.", limits(&old.server), limits(server));
    match (&old.auth, new_auth) {
        (Some(_), None) => diff.widen("[auth] removed: no gateway token is required"),
        (None, Some(_)) => diff.narrow("[auth] added: a gateway token is required"),
        (Some(old), Some(new)) => auth(&mut diff, old, new),
        (None, None) => {}
    }
    served(&mut diff, &old.routes, routes);
    upstreams(&mut diff, &old.routes, routes);
    let collector = |config: &Config| {
        let otlp = config.telemetry.otlp.as_ref()?;
        otlp.logs_uri.authority().cloned()
    };
    if let Some(address) = collector(new)
        && collector(old).as_ref() != Some(&address)
    {
        diff.widen(format!(
            "[telemetry]: records go to a new address, {address}"
        ));
    }
    if let Some(address) = telemetry.prometheus_listen
        && old.telemetry.prometheus_listen != Some(address)
    {
        diff.widen(format!(
            "[telemetry]: the metrics can be read at a new address, {address}"
        ));
    }
    diff.section("[telemetry]", &old.telemetry, telemetry);
    diff.section("[[aliases]]", &old.aliases, aliases);
    diff.section("[pricing]", &old.pricing, pricing);
    diff.section("[discovery]", &old.discovery, discovery);
    diff.section("[upgrade_check]", &old.upgrade_check, upgrade_check);
    diff
}

/// The files of the gateway's certificate.
fn files(certificate: &Certificate) -> Settings<2> {
    let Certificate {
        cert_file,
        key_file,
    } = certificate;
    [
        ("cert_file", cert_file.display().to_string()),
        ("key_file", key_file.display().to_string()),
    ]
}

/// The settings of `[server]` besides its address and certificate.
fn limits(server: &Server) -> Settings<4> {
    let Server {
        listen: _,
        certificate: _,
        max_request_body_bytes,
        max_concurrent_requests,
        drain_delay,
        shutdown_grace,
    } = server;
    [
        ("max_request_body_bytes", max_request_body_bytes.to_string()),
        (
            "max_concurrent_requests",
            max_concurrent_requests.to_string(),
        ),
        ("drain_delay", show(*drain_delay)),
        ("shutdown_grace", show(*shutdown_grace)),
    ]
}

/// Who may send requests, and for what: the tokens and identity providers of
/// two `[auth]` tables, and the limits for all of them.
fn auth(diff: &mut Comparison, old: &Auth, new: &Auth) {
    let limits = |auth: &Auth| (auth.models.clone(), auth.max_output_tokens);
    allowed(diff, "[auth]", limits(old), limits(new));
    // A token is known by its hash, and its name may change.
    let limits = |token: &Token| (token.models.clone(), token.max_output_tokens);
    fn known<'a>(list: &'a [Token], token: &Token) -> Option<&'a Token> {
        list.iter().find(|other| other.sha256 == token.sha256)
    }
    for token in &new.tokens {
        let at = format!("[[auth.tokens]] {}", token.name);
        let Some(was) = known(&old.tokens, token) else {
            diff.widen(format!("{at}: a new token"));
            continue;
        };
        allowed(diff, &at, limits(was), limits(token));
        let ends = [was.expires_at, token.expires_at];
        limit(diff, &format!("{at} expires"), ends, |end| {
            end.map_or("never".to_owned(), readable)
        });
        if was.name != token.name {
            diff.change(format!("{at}: the token was {}'s", was.name));
        }
    }
    for token in &old.tokens {
        if known(&new.tokens, token).is_none() {
            diff.narrow(format!("[[auth.tokens]] {}: token deleted", token.name));
        }
    }
    for issuer in &new.identity_providers {
        match same(&old.identity_providers, issuer) {
            None => diff.widen(format!(
                "[[auth.identity_providers]] {}: tokens from this identity provider accepted",
                issuer.issuer
            )),
            Some(before) => issuer_change(diff, before, issuer),
        }
    }
    for issuer in &old.identity_providers {
        if same(&new.identity_providers, issuer).is_none() {
            diff.narrow(format!(
                "[[auth.identity_providers]] {}: no longer accepted",
                issuer.issuer
            ));
        }
    }
}

/// What the tokens at `at` may use: models, and output tokens per request.
/// `None` stands for no limit of either.
fn allowed(
    diff: &mut Comparison,
    at: &str,
    old: (Option<Vec<ModelPattern>>, Option<u64>),
    new: (Option<Vec<ModelPattern>>, Option<u64>),
) {
    let what = format!("{at} models");
    models(diff, &what, old.0.as_deref(), new.0.as_deref());
    let what = format!("{at} max_output_tokens");
    limit(diff, &what, [old.1, new.1], |limit| {
        limit.map_or("no limit".to_owned(), |n| n.to_string())
    });
}

/// A limit that was and is, as `show` writes it: a higher one allows more, and
/// `None` the most.
fn limit(
    diff: &mut Comparison,
    what: &str,
    [old, new]: [Option<u64>; 2],
    show: impl Fn(Option<u64>) -> String,
) {
    let line = format!("{what}: {} -> {}", show(old), show(new));
    let most = |limit: Option<u64>| limit.unwrap_or(u64::MAX);
    match most(new).cmp(&most(old)) {
        Ordering::Greater => diff.widen(line),
        Ordering::Less => diff.narrow(line),
        Ordering::Equal => {}
    }
}

/// The identity provider in `list` with `idp`'s issuer.
fn same<'a>(list: &'a [IdentityProvider], idp: &IdentityProvider) -> Option<&'a IdentityProvider> {
    list.iter().find(|i| i.issuer == idp.issuer)
}

/// The same identity provider in both configs.
fn issuer_change(diff: &mut Comparison, old: &IdentityProvider, new: &IdentityProvider) {
    let name = &new.issuer;
    // Which tokens verify, and whose subject they carry: review each change.
    // The key set's keys compare in `Comparison::key_sets`.
    if old.audience != new.audience
        || old.algorithm != new.algorithm
        || old.subject_claim != new.subject_claim
    {
        diff.widen(format!(
            "[[auth.identity_providers]] {name}: audience, algorithm, or subject claim changed"
        ));
    }
    match (&old.keys, &new.keys) {
        (KeySource::File(_), KeySource::Published(_)) => diff.widen(format!(
            "[[auth.identity_providers]] {name}: every key it publishes is trusted, not only \
             those in a file"
        )),
        (KeySource::Published(_), KeySource::File(_)) => diff.widen(format!(
            "[[auth.identity_providers]] {name}: the keys in jwks_file are trusted, not those \
             it publishes"
        )),
        _ => {}
    }
    match (old.grants.is_empty(), new.grants.is_empty()) {
        // No grants: every token gets `[auth] models`.
        (false, true) => diff.widen(format!(
            "[[auth.identity_providers]] {name}: grants removed, every gateway token may \
             use the models in [auth] models"
        )),
        (true, false) => diff.narrow(format!(
            "[[auth.identity_providers]] {name}: grants added, a token matching none \
             may use no model"
        )),
        (true, true) => {}
        (false, false) => {
            let granted = |idp: &IdentityProvider, claim: &str, value: &str| -> Vec<ModelPattern> {
                idp.grants
                    .iter()
                    .filter(|g| g.claim == claim && g.value == value)
                    .flat_map(|g| g.models.iter().cloned())
                    .collect()
            };
            let mut seen: Vec<(&str, &str)> = Vec::new();
            for grant in old.grants.iter().chain(&new.grants) {
                let key = (grant.claim.as_str(), grant.value.as_str());
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                let (before, after) = (granted(old, key.0, key.1), granted(new, key.0, key.1));
                models(
                    diff,
                    &format!(
                        "[[auth.identity_providers]] {name} grant {}={}",
                        key.0, key.1
                    ),
                    Some(&before),
                    Some(&after),
                );
            }
        }
    }
}

/// A model allowlist: `None` allows every model.
fn models(
    diff: &mut Comparison,
    what: &str,
    old: Option<&[ModelPattern]>,
    new: Option<&[ModelPattern]>,
) {
    match (old, new) {
        (Some(_), None) => diff.widen(format!("{what}: every model allowed")),
        (None, Some(new)) => diff.narrow(format!("{what}: limited to {}", model_list(new))),
        (Some(old), Some(new)) => {
            for pattern in new {
                if !old.iter().any(|o| o.covers(pattern)) {
                    diff.widen(format!("{what}: {pattern} newly allowed"));
                }
            }
            for pattern in old {
                if !new.iter().any(|n| n.covers(pattern)) {
                    diff.narrow(format!("{what}: {pattern} no longer allowed"));
                }
            }
        }
        (None, None) => {}
    }
}

/// Which models each API's requests reach, and whose key pays for them:
/// the gateway's, where callers brought their own, widens.
fn served(diff: &mut Comparison, old: &Routes, new: &Routes) {
    for id in RouteId::ALL {
        let routes = [old.route(id), new.route(id)];
        // The models that the configs tell apart. A pattern, read as a name,
        // stands for the ones that no other pattern matches, and `*` for
        // those that no entry lists.
        let mut names: Vec<String> = routes
            .into_iter()
            .flatten()
            .flat_map(Route::upstreams)
            .flat_map(|u| u.models.iter().flatten())
            .map(ToString::to_string)
            .chain(["*".to_owned()])
            .collect();
        names.sort();
        names.dedup();
        let others = if names.len() > 1 {
            "any other model"
        } else {
            "any model"
        };
        for name in &names {
            let shown = if name == "*" { others } else { name };
            let what = format!("{}: {shown}", id.label());
            match routes.map(|route| key(route?, name)) {
                [None, Some(_)] => diff.widen(format!("{what} is now served")),
                [Some(_), None] => diff.narrow(format!("{what} is no longer served")),
                [
                    Some(ProviderKey::ForwardCaller),
                    Some(ProviderKey::Secret(_)),
                ] => {
                    diff.widen(format!(
                        "{what} now uses the gateway's key, where callers brought their own"
                    ));
                }
                [
                    Some(ProviderKey::Secret(_)),
                    Some(ProviderKey::ForwardCaller),
                ] => {
                    diff.narrow(format!("{what} now needs the caller's own credential"));
                }
                _ => {}
            }
        }
    }
}

/// What a request for `model` is sent with; `None` when no upstream serves
/// it. An upstream that forwards callers' credentials shares no model.
fn key<'r>(route: &'r Route, model: &str) -> Option<&'r ProviderKey> {
    let first = route.rank(b"", Some(model))?.first();
    Some(&route.upstreams().get(first)?.provider_key)
}

/// Where requests go: each upstream by its id, which is unique across the
/// routes. An address that got none before widens, as whoever runs it sees
/// the prompts and the key.
fn upstreams(diff: &mut Comparison, old: &Routes, new: &Routes) {
    for u in new.upstreams() {
        let at = format!("upstreams {:?}", u.id);
        if !old.upstreams().any(|was| was.authority == u.authority) {
            diff.widen(format!(
                "{at}: requests go to a new address, {}",
                u.authority
            ));
        }
        match old.upstreams().find(|was| was.id == u.id) {
            Some(was) => {
                diff.settings(&format!("{at} "), settings(was), settings(u));
                let (from, to) = (&was.provider_key, &u.provider_key);
                // Commands look the same, as a key may be part of one.
                if from != to && from.to_string() == to.to_string() {
                    diff.change(format!("{at} provider_key: {from} -> another command"));
                }
                let added = u.headers.keys().filter(|&n| !was.headers.contains_key(n));
                for name in was.headers.keys().chain(added) {
                    // A value may be a token, so it isn't shown.
                    let how = match (was.headers.get(name), u.headers.get(name)) {
                        (was, is) if was == is => continue,
                        (None, _) => "added",
                        (_, None) => "removed",
                        _ => "changed",
                    };
                    diff.change(format!("{at} headers: {name} {how}"));
                }
            }
            None => diff.change(format!("{at} added ({})", u.api_url())),
        }
    }
    for was in old.upstreams() {
        if !new.upstreams().any(|u| u.id == was.id) {
            diff.change(format!("upstreams {:?} removed", was.id));
        }
    }
}

/// An upstream's settings besides its id and `headers`.
fn settings(u: &Upstream) -> Settings<13> {
    let Upstream {
        id: _,
        weight,
        standby,
        provider,
        models,
        model_prefix,
        workspace_id,
        scheme: _,
        authority: _,
        path_prefix: _,
        provider_key,
        headers: _,
        ca_file,
        connect_timeout,
        response_header_timeout,
        stream_idle_timeout,
        http_version,
    } = u;
    let or_none = |text: Option<String>| text.unwrap_or_else(|| "none".to_owned());
    let http_version = match http_version {
        UpstreamHttpVersion::Auto => "auto",
        UpstreamHttpVersion::Http1 => "1.1",
    };
    let models = models.as_deref().map(model_list);
    [
        ("provider", provider.as_str().to_owned()),
        ("base_url", u.api_url()),
        ("provider_key", provider_key.to_string()),
        (
            "models",
            models.unwrap_or_else(|| "those no other lists".to_owned()),
        ),
        (
            "model_prefix",
            or_none(model_prefix.as_ref().map(ToString::to_string)),
        ),
        (
            "workspace_id",
            or_none(workspace_id.as_ref().map(ToString::to_string)),
        ),
        ("weight", weight.to_string()),
        ("standby", standby.to_string()),
        ("connect_timeout", show(*connect_timeout)),
        ("response_header_timeout", show(*response_header_timeout)),
        ("stream_idle_timeout", show(*stream_idle_timeout)),
        ("http_version", http_version.to_owned()),
        (
            "ca_file",
            or_none(ca_file.as_ref().map(|path| path.display().to_string())),
        ),
    ]
}

#[cfg(test)]
mod tests;
