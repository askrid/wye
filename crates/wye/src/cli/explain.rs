//! `wye explain`: what `wye serve` would decide for one request.
//!
//! The checks call the same functions the gateway uses (token
//! verification, [`admission::check_local_client`], the policy scanner, body
//! admission's [`BodyChecks`], session sampling) in the server's order, and
//! make no network calls, but for an identity provider's token, whose keys
//! may have to be read. Upstream selection is a pure function of request,
//! gateway token, and config, so the answer is what every replica would do.

use std::{borrow::Cow, net::SocketAddr, path::Path, sync::Arc};

use http::{HeaderMap, HeaderName, HeaderValue, header::HOST};

use gateway_core::{
    admission::{self, BodyChecks, Refusal},
    api::{self, Api, Endpoint, Kind},
    config::{Config, ProviderKey, Upstream},
    policy::{self, PolicyError},
    pricing::{self, Pico, PriceEntry, Usd},
    route::{self, FAILOVER_MAX_BODY_BYTES, FailoverReason, Route},
    token::{Identity, PREFIX, Verifier},
    upgrade::{Rule, Target, UpgradeScanner},
};

use super::{
    Env, Error, Exit,
    args::Parsed,
    emit,
    files::{self, Found},
    paint::{FORWARD, Paint, REFUSE},
    text::{model_list, plural, size},
};
use crate::{
    auth::token_from,
    proxy::Proxy,
    startup,
    usage_log::session_id,
    utc::{self, readable},
};

/// The gateway token a request carries.
pub enum CallerToken<'a> {
    /// No gateway token.
    None,
    /// A bearer token, verified as the server would, with the server's
    /// verifier.
    Token(&'a str, &'a Verifier),
    /// Whoever a policy test says it is: CI has no token.
    Trusted(Identity),
}

/// `wye explain`: the steps for one request, printed under the config it
/// read; `ActOn` when the request would be refused.
pub fn run(parsed: &Parsed<'_>, env: &impl Env) -> Result<Exit, Error> {
    let found = Found::new(parsed, env)?;
    let config = &found.config;
    let endpoint = parsed.value("endpoint").unwrap_or("/v1/messages");
    let headers = request_headers(&parsed.values("header")).map_err(Error::Usage)?;
    let token = match token_from(&headers) {
        Some(token) => Some(token.to_owned()),
        None => files::caller_token(env)?,
    };
    let targets = parsed
        .values("target-model")
        .into_iter()
        .map(Target::new)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| Error::Usage(format!("--target-model: {e}")))?;
    if !targets.is_empty() && api::endpoint(endpoint).is_none_or(|e| e.api != Api::Messages) {
        return Err(Error::Usage(
            "--target-model is for requests to /v1/messages: Wye has no rules for other APIs"
                .into(),
        ));
    }
    let body = match parsed.positional.first() {
        Some(&"-") => {
            let mut body = Vec::new();
            std::io::Read::read_to_end(&mut std::io::stdin().lock(), &mut body)
                .map_err(|e| format!("cannot read standard input: {e}"))?;
            body
        }
        Some(file) => std::fs::read(file).map_err(|e| format!("cannot read {file}: {e}"))?,
        None => {
            return Err(Error::Usage(missing_request(
                parsed.value("config"),
                &found.path,
                env,
            )));
        }
    };
    if token.is_none() && config.auth.is_some() {
        super::tell("no gateway token given: put it in $WYE_TOKEN, or in a header with -H\n");
    }
    let verifier = match &token {
        Some(token) => verifier(&found, token, env)?,
        None => None,
    };
    let caller = match (token.as_deref(), &verifier) {
        (Some(token), Some(verifier)) => CallerToken::Token(token, verifier),
        _ => CallerToken::None,
    };
    let explanation = explain(
        config,
        endpoint,
        caller,
        &headers,
        &body,
        utc::now(),
        &targets,
    );
    let report = format!("{}\n{}", found.shown(env), explanation.report());
    emit(&Paint::stdout().style(&report));
    Ok(match explanation.refused {
        Some(_) => Exit::ActOn,
        None => Exit::Done,
    })
}

/// What checks `token`, if the config has an `[auth]`. The keys of the identity
/// providers are read only if it could be one of theirs.
fn verifier(found: &Found, token: &str, env: &impl Env) -> Result<Option<Arc<Verifier>>, String> {
    let Some(auth) = &found.config.auth else {
        return Ok(None);
    };
    if token.starts_with(PREFIX) {
        return Ok(Some(Arc::new(Verifier::new(auth, None))));
    }
    let proxy = Proxy::from_env(env)?;
    let verifier = startup::verifier(&found.config, found.dir(), proxy.as_ref(), None);
    Ok(found.named(verifier)?.map(|verifier| verifier.current()))
}

/// The headers of a request: each a `Name: value` line, as curl's `-H` takes
/// it.
pub fn request_headers(lines: &[&str]) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    for line in lines {
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| format!("--header {line:?}: write it as 'Name: value'"))?;
        let name = HeaderName::from_bytes(name.trim().as_bytes())
            .map_err(|_| format!("--header {line:?}: not a header name"))?;
        let value = HeaderValue::from_str(value.trim())
            .map_err(|_| format!("--header {line:?}: not a header value"))?;
        headers.append(name, value);
    }
    Ok(headers)
}

/// The error for `wye explain` without a request: a command to copy, with
/// the request of a policy test if there is one.
fn missing_request(flag: Option<&str>, config: &Path, env: &impl Env) -> String {
    let samples = files::config_dir(config).join(files::POLICY_TESTS_DIR);
    let first = std::fs::read_dir(samples).ok().and_then(|files| {
        let paths = files.filter_map(|file| Some(file.ok()?.path()));
        paths
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .min()
    });
    match first {
        Some(sample) => {
            let c = flag.map_or(String::new(), |path| format!(" -c {path}"));
            format!(
                "missing <request.json>: a request body to explain, as in \
                 `wye explain{c} {}`; - reads standard input",
                files::tilde(&sample, env)
            )
        }
        None => "missing <request.json>: a request body to explain, in a file, or - for \
                 standard input"
            .to_owned(),
    }
}

/// The decision and the steps that led to it.
#[derive(Debug, Default)]
pub struct Explanation {
    /// One line per step, in the server's order; the last is the decision.
    pub steps: Vec<String>,
    /// `Some((status, error type, message))` when the request is refused.
    pub refused: Option<(u16, &'static str, String)>,
    /// The model the request runs on, after alias resolution, when the body
    /// was read.
    pub model: Option<String>,
    /// The route upstream's id, with a route of named upstreams.
    pub upstream: Option<String>,
}

/// A refusal ends the walk; its answer is already in the [`Explanation`].
struct Refused;

/// One stage of the walk: `Err` once the request is refused.
type Stage<T = ()> = Result<T, Refused>;

impl Explanation {
    fn step(&mut self, line: String) {
        self.steps.push(line);
    }

    fn refuse(&mut self, status: u16, kind: &'static str, message: String) -> Refused {
        self.steps
            .push(format!("{REFUSE} {status} {kind}: {message}"));
        self.refused = Some((status, kind, message));
        Refused
    }

    /// The server's status and type for `refusal`, with explain's own, more
    /// specific message.
    fn refuse_as(&mut self, refusal: &Refusal, message: String) -> Refused {
        self.refuse(refusal.status(), refusal.kind(), message)
    }

    /// A policy refusal, worded as the server words it.
    fn refuse_policy(&mut self, refusal: &Refusal) -> Refused {
        self.refuse(refusal.status(), refusal.kind(), refusal.to_string())
    }

    /// The steps as text, a line each.
    pub fn report(&self) -> String {
        self.steps.join("\n") + "\n"
    }

    /// The endpoint `path` names.
    fn endpoint(&mut self, path: &str, headers: &HeaderMap) -> Stage<Endpoint> {
        if let Some(endpoint) = api::endpoint(path) {
            self.step(format!("endpoint: POST {}", endpoint.path));
            return Ok(endpoint);
        }
        let Some(other) = api::other_endpoint(path, headers) else {
            return Err(self.refuse_as(
                &Refusal::NotProxied,
                format!("{path} is not an endpoint Wye serves"),
            ));
        };
        self.step(format!(
            "endpoint: {path}, which Wye doesn't know; the body is not read"
        ));
        Ok(other)
    }

    /// The route that serves `endpoint`, if the gateway passes it on.
    fn route<'c>(
        &mut self,
        config: &'c Config,
        endpoint: Endpoint,
        headers: &HeaderMap,
    ) -> Stage<&'c Route> {
        admission::check_endpoint(endpoint, headers, config.auth.is_some())
            .map_err(|refusal| self.refuse_policy(&refusal))?;
        let route = config.routes.get(endpoint.api);
        route.ok_or_else(|| self.refuse_policy(&Refusal::NoRoute(endpoint.api.route())))
    }

    /// The caller's identity, verified as the server verifies it; without
    /// `[auth]`, whether the request comes from a program on this machine.
    fn token(
        &mut self,
        config: &Config,
        caller: CallerToken<'_>,
        headers: &HeaderMap,
        now: u64,
    ) -> Stage<Option<Identity>> {
        if config.auth.is_none() {
            if let Err(refusal) = admission::check_local_client(headers) {
                return Err(self.refuse_policy(&refusal));
            }
            self.step(
                "gateway token: not required (no [auth]); a local client: a loopback Host, \
                 no Origin"
                    .into(),
            );
            return Ok(None);
        }
        match caller {
            CallerToken::None => {
                Err(self.refuse_as(&Refusal::Unauthenticated, "no gateway token".into()))
            }
            CallerToken::Token(token, verifier) => match verifier.verify(token, now) {
                Ok(identity) => {
                    let kind = match identity.expires_at {
                        None => "from [[auth.tokens]]".to_owned(),
                        Some(exp) => format!("from an identity provider, until {}", readable(exp)),
                    };
                    self.step(format!("gateway token: {}, {kind}", identity.subject));
                    Ok(Some(Arc::unwrap_or_clone(identity)))
                }
                Err(e) => Err(self.refuse_as(&Refusal::Unauthenticated, e.to_string())),
            },
            CallerToken::Trusted(identity) => {
                self.step(format!("gateway token: {}, not checked", identity.subject));
                Ok(Some(identity))
            }
        }
    }

    /// The body's size against `max_request_body_bytes`.
    fn body_size(&mut self, config: &Config, body: &[u8]) -> Stage {
        let limit = config.server.max_request_body_bytes;
        if body.len() as u64 > limit {
            return Err(self.refuse_as(
                &Refusal::TooLarge,
                format!("{} bytes exceed max_request_body_bytes {limit}", body.len()),
            ));
        }
        self.step(format!(
            "body: {} bytes (limit {})",
            body.len(),
            size(limit)
        ));
        Ok(())
    }

    /// Aliases, model permissions, and output-token ceilings, read from the
    /// body as the server's hold reads it. The result is the model as the
    /// body names it, `None` when it names none or the server would not read
    /// it.
    fn policy(
        &mut self,
        config: &Config,
        api: Api,
        checks: &BodyChecks<'_>,
        identity: Option<&Identity>,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Stage<Option<String>> {
        let configured = config.auth.as_ref().and_then(|a| a.models.as_deref());
        let list = |patterns: Option<&[policy::ModelPattern]>| match patterns {
            None => "any".to_owned(),
            // An identity provider's token that matched no grant.
            Some([]) => "none".to_owned(),
            Some(p) => model_list(p),
        };
        let hold = checks
            .hold(headers)
            .map_err(|refusal| self.refuse_policy(&refusal))?;
        if !hold {
            self.step(
                "model aliases, permissions, and output-token ceiling: none apply; the body is not read"
                    .into(),
            );
            return Ok(None);
        }
        if let Err(refusal) = admission::check_readable(headers) {
            return Err(self.refuse_policy(&refusal));
        }
        // The server holds the body until its model is read, decides on what
        // it knows then, and checks the rest as it streams; explain reads the
        // file the same way, as if the hold ended right after the model.
        let mut scanner = admission::scanner(api, checks.output_ceiling);
        let held = held_len(api, checks.output_ceiling, body);
        let (start, rest) = body.split_at(held);
        scanner.feed(start);
        let sent = match scanner.finish() {
            Ok(model) => Some(model.to_owned()),
            Err(PolicyError::Missing) if !checks.needs_model() => None,
            Err(e) => return Err(self.refuse_policy(&Refusal::Invalid(e))),
        };
        if let Some(sent) = &sent {
            let subject = identity.map(|i| &*i.subject);
            let model = match checks.resolve(sent, subject) {
                Some((_, resolved)) => {
                    self.step(format!(
                        "alias: {sent} resolves to {resolved}{}; the body names {resolved} upstream",
                        subject.map_or(String::new(), |s| format!(" for subject {s}"))
                    ));
                    resolved.to_string()
                }
                None => sent.clone(),
            };
            self.model = Some(model.clone());
            self.step(format!(
                "model: {model}; allowed by config: {}; by token: {}",
                list(configured),
                list(checks.granted)
            ));
            if let Err(refusal) = checks.permit(&model, sent) {
                return Err(self.refuse_policy(&refusal));
            }
        } else {
            self.step("model: the body names none".into());
        }
        if let Err(refusal) =
            checks.check_output_ceiling(api, scanner.max_output_tokens(), rest.is_empty())
        {
            return Err(self.refuse_policy(&refusal));
        }
        // A refusal in the rest aborts the upstream request mid-body, with
        // the same answer.
        if checks.checks_rest() {
            scanner.feed(rest);
            if let Some(e) = scanner.error() {
                return Err(self.refuse_policy(&Refusal::Invalid(e)));
            }
        }
        if let Some(limit) = checks.output_ceiling {
            let requested = scanner.max_output_tokens();
            if let Err(refusal) = checks.check_output_ceiling(api, requested, true) {
                return Err(self.refuse_policy(&refusal));
            }
            let field = api.output_token_field();
            self.step(match requested {
                Some(requested) => format!("{field}: {requested} (ceiling {limit})"),
                None => format!("{field}: absent (ceiling {limit}; the provider requires it)"),
            });
        }
        Ok(sent)
    }

    /// The upstream the route picks for this request (upstream selection),
    /// and the order failover would follow. `sent`: the model as the body
    /// names it.
    fn selection<'r>(
        &mut self,
        route: &'r Route,
        kind: Kind,
        sent: Option<String>,
        session: Option<&[u8]>,
        identity: Option<&Identity>,
    ) -> Stage<&'r Upstream> {
        let key = route::affinity_key(session, identity.map(|i| &*i.subject)).unwrap_or_default();
        let ranking = match kind {
            Kind::Other => Some(route.fixed()),
            _ => route.rank(key, self.model.as_deref()),
        };
        let Some(ranking) = ranking else {
            let refusal = Refusal::Unserved(sent.unwrap_or_default().into());
            return Err(self.refuse_policy(&refusal));
        };
        let upstreams = route.upstreams();
        let Some(upstream) = upstreams.get(ranking.first()) else {
            unreachable!("a ranking has at least one of the route's upstreams")
        };
        let id = &upstream.id;
        self.upstream = Some(id.to_string());
        let picked = match (ranking.iter().count(), self.model.as_deref()) {
            _ if upstreams.len() == 1 => format!("{id}, the route's only one"),
            (1, Some(model)) => format!("{id}, the only one that serves {model}"),
            (1, None) => format!("{id}, the one for requests whose model Wye can't tell"),
            (serving, model) => {
                let how = match (ranking.sharing(), session, identity) {
                    (0, _, _) => "all standby, in config order",
                    (1, _, _) => "the only one not standby",
                    (_, Some(_), _) => "cache affinity by session id",
                    (_, None, Some(_)) => "cache affinity by token subject",
                    (_, None, None) => "cache affinity by nothing: no session id or token",
                };
                let of = match model {
                    Some(model) if serving < upstreams.len() => {
                        format!("{serving} that serve {model}")
                    }
                    _ => serving.to_string(),
                };
                format!("{id} of {of} ({how})")
            }
        };
        self.step(format!("selection: upstream {picked}"));
        if ranking.fails_over() {
            let next: Vec<String> = ranking
                .iter()
                .skip(1)
                .filter_map(|i| upstreams.get(i))
                .map(|u| match u.standby {
                    true => format!("{} (standby)", u.id),
                    false => u.id.to_string(),
                })
                .collect();
            let reasons: Vec<&str> = FailoverReason::ALL
                .into_iter()
                .map(FailoverReason::as_str)
                .collect();
            self.step(format!(
                "failover: on {} to {} in that order, for bodies up to {}",
                reasons.join(", "),
                next.join(", "),
                size(FAILOVER_MAX_BODY_BYTES)
            ));
        }
        Ok(upstream)
    }

    /// Where the request goes, with the method if only one is served there,
    /// and the credential it carries.
    fn upstream(&mut self, upstream: &Upstream, kind: Kind, path: &str) {
        self.step(format!(
            "upstream: {}{}{}",
            if kind == Kind::Other { "" } else { "POST " },
            upstream.api_url(),
            api::unversioned(path)
        ));
        if let Some(workspace) = &upstream.workspace_id {
            self.step(format!("workspace: {workspace}, as anthropic-workspace-id"));
        }
        let header = upstream.provider.key_header();
        self.step(match &upstream.provider_key {
            ProviderKey::ForwardCaller => "credential: the caller's own (passthrough)".into(),
            ProviderKey::None => "credential: none, for a provider on this machine".into(),
            ProviderKey::Secret(source) => format!("provider key: {header} from {source}"),
        });
    }

    /// The name the provider gets and the price, for the model the body
    /// names.
    fn model_and_price(
        &mut self,
        config: &Config,
        upstream: &Upstream,
        endpoint: Endpoint,
        output_ceiling: Option<u64>,
        body: &[u8],
    ) {
        // The gateway reads the model for a prefix even when no policy does;
        // explain reads it for the price too.
        let model = self.model.clone().or_else(|| {
            let mut scanner = admission::scanner(endpoint.api, output_ceiling);
            scanner.feed(body);
            scanner.finish().ok().map(str::to_owned)
        });
        if let Some(model) = &model
            && let Some(prefix) = &upstream.model_prefix
            && let Some(prefix) = prefix.needed_by(model)
        {
            self.step(format!(
                "model_prefix: the body names {prefix}{model} upstream"
            ));
        }
        if let Some(model) = &model
            && endpoint.costs()
        {
            let id = &upstream.id;
            let own = config.pricing.as_ref();
            self.step(
                match pricing::find(own, upstream.provider, Some(id), model) {
                    Some((entry, version)) => format!(
                        "price: {model} at {id}: {} (pricing version {version})",
                        prices(entry)
                    ),
                    None => {
                        format!("price: none for {model} at {id}; its cost is recorded as unknown")
                    }
                },
            );
        }
    }

    /// The upgrade check, which reads Anthropic request bodies, against
    /// `targets`, else `[upgrade_check]`'s.
    fn upgrade_check(&mut self, config: &Config, body: &[u8], targets: &[Target]) {
        let targets = match &config.upgrade_check {
            Some(check) if targets.is_empty() => &check.targets,
            _ => targets,
        };
        if targets.is_empty() {
            return;
        }
        let mut scanner = UpgradeScanner::new();
        scanner.feed(body);
        for target in targets {
            let rules: Vec<Rule> = target.issues(scanner.findings()).collect();
            if rules.is_empty() {
                self.step(format!(
                    "upgrade check: it breaks none of the rules that Wye has for {}",
                    target.name()
                ));
            }
            for rule in rules {
                self.step(format!(
                    "upgrade check: {} would reject it: {} ({}; {})",
                    target.name(),
                    rule.name(),
                    rule.fix(),
                    rule.source()
                ));
            }
        }
    }
}

/// Explains a request to `path` with `headers` and `body`, and the `caller`'s
/// gateway token, at Unix time `now`. The client's session id is read from
/// `headers`, as the server reads it; without a `Host`, the request is a
/// local client's, which names the listen address. Upgrade checks run
/// against `targets`, or, when empty, against `[upgrade_check] targets`.
pub fn explain(
    config: &Config,
    path: &str,
    caller: CallerToken<'_>,
    headers: &HeaderMap,
    body: &[u8],
    now: u64,
    targets: &[Target],
) -> Explanation {
    let mut out = Explanation::default();
    // The server's checks, in its order. Each stage records its steps; a
    // refusal ends the walk with its answer already recorded.
    let _ = (|| -> Stage {
        // The server matches the path; the query string is forwarded.
        let path = path.split_once('?').map_or(path, |(path, _)| path);
        let endpoint = out.endpoint(path, headers)?;
        let Endpoint { api, kind, .. } = endpoint;
        let session = session_id(headers).map(HeaderValue::as_bytes);
        let headers = with_host(headers, config.server.listen);
        let identity = out.token(config, caller, &headers, now)?;
        let identity = identity.as_ref();
        let route = out.route(config, endpoint, &headers)?;
        if kind == Kind::Other {
            let upstream = out.selection(route, kind, None, session, identity)?;
            out.upstream(upstream, kind, path);
        } else {
            out.body_size(config, body)?;
            let checks = BodyChecks::new(
                config.auth.as_ref().and_then(|a| a.models.as_deref()),
                config.auth.as_ref().and_then(|a| a.max_output_tokens),
                config.aliases.as_ref(),
                identity,
                kind,
                route.reads_model(),
            );
            let sent = out.policy(config, api, &checks, identity, &headers, body)?;
            let upstream = out.selection(route, kind, sent, session, identity)?;
            out.upstream(upstream, kind, path);
            out.model_and_price(config, upstream, endpoint, checks.output_ceiling, body);
            if api == Api::Messages {
                out.upgrade_check(config, body, targets);
            }
        }
        out.step(FORWARD.into());
        Ok(())
    })();
    out
}

/// `headers`, with the `Host` a local client sends, the listen address,
/// when they have none.
fn with_host(headers: &HeaderMap, listen: SocketAddr) -> Cow<'_, HeaderMap> {
    if headers.contains_key(HOST) {
        return Cow::Borrowed(headers);
    }
    let mut headers = headers.clone();
    if let Ok(listen) = HeaderValue::from_str(&listen.to_string()) {
        headers.insert(HOST, listen);
    }
    Cow::Owned(headers)
}

/// Bytes of `body` through the end of its top-level `model` value, where
/// the server's hold ends; the whole body when there is none to find.
fn held_len(api: Api, output_ceiling: Option<u64>, body: &[u8]) -> usize {
    let mut probe = admission::scanner(api, output_ceiling);
    probe.feed(body);
    probe
        .model_span()
        .and_then(|span| usize::try_from(span.end + 1).ok())
        .filter(|&end| end <= body.len())
        .unwrap_or(body.len())
}

/// An entry's prices per million tokens, exact and with at least two
/// decimals, as `[pricing]` writes them.
fn prices(entry: &PriceEntry) -> String {
    let per_mtok = |p: Pico| {
        let usd = Usd(p.saturating_mul(1_000_000)).to_string();
        match usd.split_once('.').map(|(_, decimals)| decimals.len()) {
            None => format!("{usd}.00"),
            Some(1) => format!("{usd}0"),
            Some(_) => usd,
        }
    };
    let p = &entry.prices;
    let mut text = format!(
        "input ${}, output ${}",
        per_mtok(p.input),
        per_mtok(p.output)
    );
    for (name, price) in [
        ("cache read", p.cache_read),
        ("cache write", p.cache_write),
        ("long cache write", p.cache_write_long),
    ] {
        if let Some(price) = price {
            text.push_str(&format!(", {name} ${}", per_mtok(price)));
        }
    }
    text.push_str(" per million tokens");
    if let Some(first) = entry.tiers.first() {
        text.push_str(&format!(
            "; {}, the first above {} prompt tokens",
            plural(entry.tiers.len() as u64, "tier", "tiers"),
            first.above_prompt_tokens
        ));
    }
    text
}

#[cfg(test)]
mod tests;
