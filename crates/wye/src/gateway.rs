//! Admission, upstream selection, forwarding, and gateway-generated responses.

use std::{
    convert::Infallible,
    fmt,
    net::IpAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use bytes::Bytes;
use gateway_core::{
    admission::{self, Refusal},
    alias::Aliases,
    api,
    config::{CLIENT_WRITE_TIMEOUT, Config, MAX_TOTAL_KEPT_BYTES, Provider, Routes, UpgradeCheck},
    policy::ModelPattern,
    pricing::Pricing,
    route::{FAILOVER_MAX_BODY_BYTES, Route},
    token::Identity,
};
use http::{HeaderName, Method, Request, Response, StatusCode};
use http_body_util::{Either, Full};
use hyper::body::Incoming;
use rustls::ServerConfig;

use crate::{
    Resources, StartupError,
    auth::{LiveVerifier, authenticate, token_from},
    discovery::ModelCatalog,
    failover::Bounds,
    gauge::Gauge,
    message,
    server::same_machine,
    startup::Tried,
    upstream::{PoolClock, Upstream, UpstreamBody, watch_for_sleep},
    usage_log::{AgentHeaders, Metrics, Observed, OtlpTarget, RequestInfo, Sinks, UsageLog},
};

mod admit;
mod forward;
mod responses;

use responses::empty;

pub(crate) type ResBody = Either<Full<Bytes>, Observed<UpstreamBody<Incoming>>>;

/// W3C trace context: the parent of the request's OTLP span.
const TRACEPARENT: HeaderName = HeaderName::from_static("traceparent");

/// What a config makes: everything that a request needs, shared by every
/// connection. Only its gauges (in flight, held bytes, failover bytes), its
/// metrics, the draining flag, and the upstream pools' clock change. Another
/// config makes another gateway, which takes the next requests
/// ([`crate::serve`]).
pub struct Gateway {
    /// Checks gateway tokens; `None` on a loopback-only gateway without `[auth]`.
    pub(crate) verifier: Option<LiveVerifier>,
    /// The configured routes, ready to forward.
    routes: Routes<ApiRoute>,
    /// The clock the upstreams' pooled connections age by, which counts the
    /// host's sleeps.
    pool_clock: PoolClock,
    /// What tells a sleep: `SystemTime::now`, but for tests.
    wall_clock: fn() -> SystemTime,
    /// Models any gateway token may use; `None` allows every model.
    models: Option<Vec<ModelPattern>>,
    /// Largest output-token maximum any request may ask for.
    max_output_tokens: Option<u64>,
    /// `GET /v1/models`, when `[discovery]` is configured.
    catalog: Option<ModelCatalog>,
    /// `[[aliases]]`, resolved while the body's `model` is held.
    aliases: Option<Aliases>,
    /// Request bytes held while reading `model`, across all requests.
    held_bytes: Gauge,
    /// Request bytes kept for failover, across all requests.
    kept_bytes: Gauge,
    max_total_held_bytes: usize,
    /// What a body kept for failover stays within: the per-request bound
    /// and the process-wide one.
    failover_bounds: Bounds,
    /// OTLP export of usage records, when `[telemetry]` is configured.
    otlp: Option<Arc<OtlpTarget>>,
    /// `[pricing]`, which prices usage records in the writer task before the
    /// list built in does.
    pricing: Option<Arc<Pricing>>,
    /// `[upgrade_check]`: target models and the share of sessions checked.
    upgrade_check: Option<UpgradeCheck>,
    max_request_body_bytes: usize,
    in_flight: Gauge,
    max_concurrent_requests: usize,
    /// What was counted since the process started.
    pub(crate) metrics: Arc<Metrics>,
    draining: AtomicBool,
    /// What HTTPS connections need, if the gateway has a certificate. Other
    /// machines can't use plain HTTP then.
    pub(crate) https: Option<Arc<ServerConfig>>,
    /// Which clients count as programs on this machine: those that
    /// `server::same_machine` says, but for tests.
    pub(crate) same_machine: fn(IpAddr, IpAddr) -> bool,
    /// Open client connections `serve` accepts at once.
    pub(crate) max_connections: usize,
    pub(crate) drain_delay: Duration,
    pub(crate) shutdown_grace: Duration,
    pub(crate) client_write_timeout: Duration,
}

/// One API's route: how a request picks an upstream, and the upstreams, in
/// the route's order.
struct ApiRoute {
    route: Route,
    upstreams: Box<[Upstream]>,
}

impl Gateway {
    /// `resources` come from [`Resources::resolve`] on the same `config`.
    pub fn new(config: &Config, resources: Resources) -> Result<Self, StartupError> {
        if resources.upstreams.len() != config.routes.upstreams().count() {
            return Err(StartupError::UpstreamCount);
        }
        let otlp_roots = resources.all_extra_roots();
        let proxy = resources.proxy;
        // Resources come in `Routes::upstreams` order: Claude's, then OpenAI's.
        let mut resolved = resources.upstreams.into_iter();
        let pool_clock = PoolClock::default();
        let build = |route: &Route| -> Result<ApiRoute, StartupError> {
            let upstreams = route
                .upstreams()
                .iter()
                .zip(resolved.by_ref())
                .map(|(upstream, resources)| {
                    Upstream::new(upstream, resources, proxy.clone(), &pool_clock)
                        .map_err(|e| e.in_upstream(upstream))
                })
                .collect::<Result<_, _>>()?;
            Ok(ApiRoute {
                route: route.clone(),
                upstreams,
            })
        };
        let routes = config.routes.try_map(build)?;
        let in_flight = Gauge::default();
        Ok(Self {
            verifier: resources.verifier,
            routes,
            pool_clock,
            wall_clock: SystemTime::now,
            models: config.auth.as_ref().and_then(|auth| auth.models.clone()),
            max_output_tokens: config.auth.as_ref().and_then(|auth| auth.max_output_tokens),
            catalog: config.discovery.as_ref().map(|discovery| {
                ModelCatalog::new(
                    discovery,
                    config.aliases.as_ref(),
                    config.auth.as_ref().and_then(|auth| auth.models.as_deref()),
                )
            }),
            aliases: config.aliases.clone(),
            held_bytes: Gauge::default(),
            kept_bytes: Gauge::default(),
            max_total_held_bytes: usize::try_from(config.server.max_total_held_bytes())
                .unwrap_or(usize::MAX),
            failover_bounds: Bounds {
                max_body: usize::try_from(FAILOVER_MAX_BODY_BYTES).unwrap_or(usize::MAX),
                max_kept: usize::try_from(MAX_TOTAL_KEPT_BYTES).unwrap_or(usize::MAX),
            },
            otlp: config
                .telemetry
                .otlp
                .as_ref()
                .map(|otlp| {
                    let headers = resources.otlp_headers;
                    OtlpTarget::new(otlp, &otlp_roots, proxy.clone(), headers)
                })
                .transpose()?
                .map(Arc::new),
            pricing: config.pricing.clone().map(Arc::new),
            upgrade_check: config.upgrade_check.clone(),
            max_request_body_bytes: usize::try_from(config.server.max_request_body_bytes)
                .map_err(|_| StartupError::BodyLimitTooLarge)?,
            metrics: Arc::new(Metrics::new(in_flight.clone())),
            in_flight,
            max_concurrent_requests: config.server.max_concurrent_requests,
            draining: AtomicBool::new(false),
            https: resources.https,
            same_machine,
            max_connections: config.server.max_connections(),
            drain_delay: config.server.drain_delay,
            shutdown_grace: config.server.shutdown_grace,
            client_write_timeout: CLIENT_WRITE_TIMEOUT,
        })
    }

    /// The gateway in the place of `old`. Requests that `old` still answers
    /// count against its limits too, and the metrics go on.
    pub fn after(self, old: &Self) -> Self {
        Self {
            held_bytes: old.held_bytes.clone(),
            kept_bytes: old.kept_bytes.clone(),
            in_flight: old.in_flight.clone(),
            metrics: Arc::clone(&old.metrics),
            ..self
        }
    }

    /// The gateway with another client write timeout than
    /// [`CLIENT_WRITE_TIMEOUT`], so a test need not wait a minute for one.
    #[doc(hidden)]
    pub fn with_client_write_timeout(self, client_write_timeout: Duration) -> Self {
        Self {
            client_write_timeout,
            ..self
        }
    }

    /// The gateway that takes every client for one on another machine, so a
    /// test needs no second machine.
    #[doc(hidden)]
    pub fn with_distant_clients(self) -> Self {
        Self {
            same_machine: |_, _| false,
            ..self
        }
    }

    /// The gateway with another wall clock than the system's: one that jumps
    /// ahead looks like a sleep of the host, so a test need not sleep the
    /// machine.
    #[doc(hidden)]
    pub fn with_wall_clock(self, wall_clock: fn() -> SystemTime) -> Self {
        Self { wall_clock, ..self }
    }

    /// Reads the keys again that are old by `now`, from the commands that print
    /// them and the identity providers that publish them, and waits for each.
    /// Requests go on with the old key until there is a new one.
    pub(crate) fn renew_keys(&self, now: SystemTime) {
        let say = |whose: fmt::Arguments<'_>, tried: Option<Tried>| match tried
            .filter(|tried| tried.news)
            .map(|tried| tried.outcome)
        {
            Some(Err(why)) => message(format_args!(
                "no new key, so the old one stays in use: {whose}: {why}"
            )),
            Some(Ok(())) => message(format_args!("there is a new key again: {whose}")),
            None => {}
        };
        let routes = self.routes.iter().map(|(_, route)| route);
        for upstream in routes.flat_map(|route| route.upstreams.iter()) {
            let id = &upstream.id;
            say(format_args!("upstreams {id:?}"), upstream.auth.renew(now));
            for (name, value) in &upstream.headers {
                let whose = format_args!("upstreams {id:?}: headers {name:?}");
                say(whose, value.renew(now));
            }
        }
        if let Some(otlp) = &self.otlp {
            say(format_args!("telemetry"), otlp.headers.renew(now));
        }
        if let Some(verifier) = &self.verifier {
            verifier.renew(now);
        }
    }

    /// Watches for the host's sleeps, which age the upstreams' pooled
    /// connections, until dropped.
    pub(crate) fn watch_for_sleep(&self) -> impl Future<Output = Infallible> + use<> {
        watch_for_sleep(self.pool_clock.clone(), self.wall_clock)
    }

    /// The caller's identity when gateway tokens are configured, `None`
    /// when they are not; `Err` for a missing or invalid token, or, without
    /// tokens, for a request a web page may have sent.
    fn identify(&self, headers: &http::HeaderMap) -> Result<Option<Arc<Identity>>, Refusal> {
        match &self.verifier {
            Some(verifier) => authenticate(&verifier.current(), headers)
                .map(Some)
                .map_err(|_| Refusal::Unauthenticated),
            None => admission::check_local_client(headers).map(|()| None),
        }
    }

    /// Endpoints Wye answers itself.
    fn local(&self, req: &Request<Incoming>) -> Response<ResBody> {
        match (req.method(), req.uri().path()) {
            // Claude Code's best-effort connection warm-up probe; carries no data.
            (&Method::HEAD, "/api/hello") => empty(StatusCode::OK),
            // Uptime checkers ask with either method. `wye run` sends its
            // token along, to hear whether that is a good one.
            (&Method::GET | &Method::HEAD, crate::HEALTH_PATH) => {
                let token = self.verifier.is_some() && token_from(req.headers()).is_some();
                empty(if token && self.identify(req.headers()).is_err() {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::OK
                })
            }
            (&Method::GET | &Method::HEAD, "/readyz") => {
                empty(if self.draining.load(Ordering::Relaxed) {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    StatusCode::OK
                })
            }
            #[cfg(feature = "alloc-stats")]
            (&Method::GET, "/debug/alloc") => {
                responses::json(Bytes::from(crate::alloc_stats::snapshot().to_json()))
            }
            _ => responses::not_proxied(),
        }
    }

    /// What the usage log writes besides stdout.
    pub(crate) fn sinks(&self) -> Sinks {
        Sinks {
            metrics: Arc::clone(&self.metrics),
            otlp: self.otlp.clone(),
            pricing: self.pricing.clone(),
            upgrade_targets: self
                .upgrade_check
                .as_ref()
                .map(|check| Arc::from(&*check.targets)),
        }
    }

    /// From now on `/readyz` fails; requests are still served.
    ///
    /// `Relaxed`: the flag publishes no other memory, and a readiness probe
    /// that races the signal may see either answer.
    pub(crate) fn start_draining(&self) {
        self.draining.store(true, Ordering::Relaxed);
    }

    /// The answer to `req`, whose connection is `exposed` if others on the
    /// network can read it.
    pub(crate) async fn handle(
        &self,
        req: Request<Incoming>,
        log: &UsageLog,
        exposed: bool,
    ) -> Response<ResBody> {
        let answer = self.answer(req, log, exposed).await;
        // Wye's own answer can be ready before the rest of the request has
        // come. hyper then closes the connection, and the answer says so only
        // if hyper gets to look for the rest before it sends the answer. A
        // load balancer that isn't told can send the next caller's request
        // there.
        if matches!(answer.body(), Either::Left(_)) {
            tokio::task::yield_now().await;
        }
        answer
    }

    async fn answer(
        &self,
        req: Request<Incoming>,
        log: &UsageLog,
        exposed: bool,
    ) -> Response<ResBody> {
        let path = req.uri().path();
        let known = match *req.method() {
            Method::POST => api::endpoint(path),
            _ => None,
        };
        let endpoint = known.or_else(|| api::other_endpoint(path, req.headers()));
        if exposed && self.https.is_some() {
            return responses::needs_https(endpoint.map(|endpoint| endpoint.api));
        }
        let Some(endpoint) = endpoint else {
            return self.local(&req);
        };
        let api = endpoint.api;
        let mut info = RequestInfo {
            endpoint,
            method: req.method().clone(),
            traceparent: req.headers().get(TRACEPARENT).cloned(),
            agent: AgentHeaders::from_headers(req.headers()),
            identity: None,
            requested_model: None,
            upgrade: None,
            upstream: None,
            provider: Provider::of_route(api.route()),
            failovers: Vec::new(),
            started: Instant::now(),
        };
        match self.identify(req.headers()) {
            Ok(identity) => info.identity = identity,
            Err(refusal) => return log.refused(info, responses::refuse(api, &refusal)),
        }
        match self.own_answer(&req, &info) {
            Some(answer) => answer,
            None => self.forward(req, info, log).await,
        }
    }

    /// Wye's answer to a request that it doesn't pass on, if this is one:
    /// the config's list of models, or why not. It leaves no record, since
    /// no provider hears of the request.
    fn own_answer(&self, req: &Request<Incoming>, info: &RequestInfo) -> Option<Response<ResBody>> {
        let (endpoint, uri) = (info.endpoint, req.uri());
        if let Some(catalog) = &self.catalog
            && api::unversioned(uri.path()) == "/models"
            && !is_codex_catalog(uri.query())
        {
            let identity = info.identity.as_deref();
            return Some(responses::json(catalog.list(
                identity.and_then(|i| i.models.as_deref()),
                identity.map(|i| &*i.subject),
            )));
        }
        let shared = self.verifier.is_some();
        let refusal = match admission::check_endpoint(endpoint, req.headers(), shared) {
            Err(refusal) => refusal,
            // Its answer repeats the request as the provider got it, with
            // the provider key.
            Ok(()) if *req.method() == Method::TRACE => Refusal::NotProxied,
            Ok(()) if self.routes.get(endpoint.api).is_some() => return None,
            Ok(()) => Refusal::NoRoute(endpoint.api.route()),
        };
        Some(responses::refuse(endpoint.api, &refusal))
    }
}

/// Codex asks `GET {base_url}/models?client_version=...` for its own catalog
/// format, not Claude Code's. Without an answer it uses the one it brings.
fn is_codex_catalog(query: Option<&str>) -> bool {
    query.is_some_and(|q| q.split('&').any(|pair| pair.starts_with("client_version=")))
}

/// A request's declared `content-length`, if it has a valid one.
fn content_length(headers: &http::HeaderMap) -> Option<u64> {
    headers
        .get(http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::is_codex_catalog;

    #[test]
    fn codex_catalog_requests_are_recognized() {
        assert!(is_codex_catalog(Some("client_version=0.130.0")));
        assert!(is_codex_catalog(Some("limit=5&client_version=1")));
        assert!(!is_codex_catalog(Some("limit=1000")));
        assert!(!is_codex_catalog(None));
    }
}
