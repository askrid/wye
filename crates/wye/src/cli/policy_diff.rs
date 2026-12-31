//! `wye policy-diff`: what a config change does to access, for review and
//! CI. It compares two configs offline and lists every setting that differs.
//! One that lets anyone do more, or sends requests or records to an address
//! that got none before, widens access and makes the command exit non-zero,
//! so it can require a second review.
//!
//! Model patterns compare by coverage: `claude-*` covers `claude-opus-*`
//! and `claude-opus-5-5`, so narrowing a list never reads as widening.

use std::{fmt::Debug, path::Path};

use gateway_core::{
    config::{
        Auth, Config, IdentityProvider, OwnIssuer, ProviderKey, Routes, Server, Upstream,
        UpstreamHttpVersion,
    },
    duration::show,
    policy::ModelPattern,
    route::{Route, RouteId},
};

use super::{
    Error, Exit,
    args::Parsed,
    files,
    paint::{NARROWS, NOT_WIDENED, WIDENED, WIDENS},
    text::model_list,
};
use crate::{StartupError, startup::key_set};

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
pub struct PolicyDiff {
    lines: Vec<(Effect, String)>,
}

impl PolicyDiff {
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

    /// Adds what the identity providers' key sets change, each read from
    /// its config's `jwks_file` relative to that config's directory: a key
    /// newly trusted widens.
    pub fn key_sets(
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
            let (was, now) = (key_set(before, old_dir)?, key_set(issuer, new_dir)?);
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

/// `wye policy-diff`: the comparison of two configs, key sets included,
/// printed; `ActOn` when a change widens access.
pub fn run(parsed: &Parsed<'_>) -> Result<Exit, Error> {
    let [old, new] = parsed.positional.as_slice() else {
        return Err(Error::Usage("policy-diff takes two configs".into()));
    };
    let (old, new) = (Path::new(old), Path::new(new));
    let (before, after) = (files::load(old)?, files::load(new)?);
    let mut diff = policy_diff(&before, &after);
    diff.key_sets(
        &before,
        files::config_dir(old),
        &after,
        files::config_dir(new),
    )
    .map_err(|e| e.to_string())?;
    Ok(super::act_on(&diff.report(), diff.widens()))
}

/// Settings by their names in config, and their values as text.
type Settings<const N: usize> = [(&'static str, String); N];

/// Compares `old` with `new`; [`PolicyDiff::key_sets`] adds the key sets.
pub fn policy_diff(old: &Config, new: &Config) -> PolicyDiff {
    // No `..` in this pattern and those of `limits` and `settings`: a new
    // setting doesn't compile until it is compared too.
    let Config {
        server,
        routes,
        auth: new_auth,
        cache_diagnostics,
        telemetry,
        discovery,
        aliases,
        pricing,
        upgrade_check,
    } = new;
    let mut diff = PolicyDiff::default();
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
        let telemetry = config.telemetry.as_ref()?;
        telemetry.otlp_logs_uri.authority().cloned()
    };
    if let Some(address) = collector(new)
        && collector(old).as_ref() != Some(&address)
    {
        diff.widen(format!(
            "[telemetry]: records go to a new address, {address}"
        ));
    }
    diff.section("[telemetry]", &old.telemetry, telemetry);
    diff.section("[[aliases]]", &old.aliases, aliases);
    diff.section("[pricing]", &old.pricing, pricing);
    diff.section("[discovery]", &old.discovery, discovery);
    diff.section(
        "[cache_diagnostics]",
        &old.cache_diagnostics,
        cache_diagnostics,
    );
    diff.section("[upgrade_check]", &old.upgrade_check, upgrade_check);
    diff
}

/// The settings of `[server]` besides `listen`.
fn limits(server: &Server) -> Settings<4> {
    let Server {
        listen: _,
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

/// Who may send requests: the models, ceilings, token lifetimes, Wye's own
/// tokens, and the identity providers of two `[auth]` tables.
fn auth(diff: &mut PolicyDiff, old: &Auth, new: &Auth) {
    models(
        diff,
        "[auth] models",
        old.models.as_deref(),
        new.models.as_deref(),
    );
    match (old.max_output_tokens, new.max_output_tokens) {
        (Some(a), None) => diff.widen(format!("[auth] max_output_tokens: {a} -> no ceiling")),
        (Some(a), Some(b)) if b > a => diff.widen(format!("[auth] max_output_tokens: {a} -> {b}")),
        (Some(a), Some(b)) if b < a => diff.narrow(format!("[auth] max_output_tokens: {a} -> {b}")),
        (None, Some(b)) => diff.narrow(format!("[auth] max_output_tokens: no ceiling -> {b}")),
        _ => {}
    }
    let (a, b) = (old.max_gateway_token_ttl, new.max_gateway_token_ttl);
    let ttl = || format!("[auth] max_gateway_token_ttl: {} -> {}", show(a), show(b));
    if b > a {
        diff.widen(ttl());
    } else if b < a {
        diff.narrow(ttl());
    }
    match (&old.own, &new.own) {
        (None, Some(_)) => diff.widen("[auth] Wye tokens accepted"),
        (Some(_), None) => diff.narrow("[auth] Wye tokens no longer accepted"),
        (Some(old), Some(new)) => {
            if old.audience != new.audience {
                diff.widen(format!(
                    "[auth] audience: {} -> {}",
                    old.audience, new.audience
                ));
            }
            // Keys compare by thumbprint, which names a key in tokens and
            // in `wye explain`.
            let trusts = |issuer: &OwnIssuer, thumbprint: &str| {
                issuer.keys.iter().any(|k| k.thumbprint == thumbprint)
            };
            for key in &new.keys {
                if !trusts(old, &key.thumbprint) {
                    diff.widen(format!(
                        "[auth] signing_keys {}: a new signing key is trusted",
                        key.thumbprint
                    ));
                }
            }
            for key in &old.keys {
                if !trusts(new, &key.thumbprint) {
                    diff.narrow(format!(
                        "[auth] signing_keys {}: no longer trusted",
                        key.thumbprint
                    ));
                }
            }
        }
        (None, None) => {}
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

/// The identity provider in `list` with `idp`'s issuer.
fn same<'a>(list: &'a [IdentityProvider], idp: &IdentityProvider) -> Option<&'a IdentityProvider> {
    list.iter().find(|i| i.issuer == idp.issuer)
}

/// The same identity provider in both configs.
fn issuer_change(diff: &mut PolicyDiff, old: &IdentityProvider, new: &IdentityProvider) {
    let name = &new.issuer;
    // Which tokens verify, and whose subject they carry: review each change.
    // The key set's keys compare in `PolicyDiff::key_sets`.
    if old.audience != new.audience
        || old.algorithm != new.algorithm
        || old.subject_claim != new.subject_claim
    {
        diff.widen(format!(
            "[[auth.identity_providers]] {name}: audience, algorithm, or subject claim changed"
        ));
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
    diff: &mut PolicyDiff,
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
fn served(diff: &mut PolicyDiff, old: &Routes, new: &Routes) {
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
fn upstreams(diff: &mut PolicyDiff, old: &Routes, new: &Routes) {
    for u in new.upstreams() {
        let at = format!("upstreams {:?}", u.id);
        if !old.upstreams().any(|was| was.authority == u.authority) {
            diff.widen(format!(
                "{at}: requests go to a new address, {}",
                u.authority
            ));
        }
        match old.upstreams().find(|was| was.id == u.id) {
            Some(was) => diff.settings(&format!("{at} "), settings(was), settings(u)),
            None => diff.change(format!("{at} added ({})", u.api_url())),
        }
    }
    for was in old.upstreams() {
        if !new.upstreams().any(|u| u.id == was.id) {
            diff.change(format!("upstreams {:?} removed", was.id));
        }
    }
}

/// An upstream's settings besides its id.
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
