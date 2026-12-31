//! Forwarding to an upstream of the route.
//!
//! Request and response bodies stream through without buffering. The one
//! change a request body can carry is what it has in the place of its model
//! ([`Naming`](gateway_core::naming::Naming)), made before forwarding; the
//! body is read in passing for model permissions, output-token ceilings, and
//! upgrade checks, when those are on.
//!
//! Headers change only where listed. On the request:
//!
//! - the URI and `host`, for the upstream's;
//! - hop-by-hop headers, removed;
//! - `accept-encoding`, always `identity`;
//! - the credential headers, those that choose what a key bills
//!   (`anthropic-workspace-id`, `openai-organization`, `openai-project`), and
//!   the beta of a login ([`drop_login_beta`]), unless the caller's own
//!   credential goes on;
//! - cookies, and what a proxy in front of Wye added ([`is_proxys`]),
//!   unless the caller's own credential goes on;
//! - `anthropic-workspace-id`, for the config's `workspace_id`;
//! - `content-length`, if the body changed.
//!
//! On the response: hop-by-hop headers, and, with a provider key, the ones
//! naming the account it belongs to ([`ACCOUNT_HEADERS`]).

mod body;
mod clock;
mod connect;
mod error;
mod pool;
mod refusal;

use std::{sync::Arc, time::Duration};

use gateway_core::{api, config};
use http::{
    HeaderMap, HeaderName, HeaderValue, Request, Response, Uri, Version,
    header::{
        ACCEPT_ENCODING, AUTHORIZATION, CONNECTION, Entry, HOST, PROXY_AUTHENTICATE,
        PROXY_AUTHORIZATION, TE, TRAILER, TRANSFER_ENCODING, UPGRADE,
    },
    uri::{Authority, PathAndQuery, Scheme},
};
use hyper::body::Incoming;
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use rustls::pki_types::CertificateDer;

pub(crate) use body::UpstreamBody;
use clock::POOL_IDLE_TIMEOUT;
pub(crate) use clock::{PoolClock, watch_for_sleep};
use connect::{ConnectTimeout, Resolver};
pub(crate) use error::UpstreamError;
use pool::ClientPool;
pub(crate) use refusal::BodyRefusal;
use refusal::{RefusalSlot, Refusing, body_refusal};

use crate::{
    StartupError, X_API_KEY,
    failover::FailoverBody,
    proxy::{Proxy, ViaProxy},
    request_body::{ClientBody, RequestBody},
    scanned_body::{ScannedBody, UpgradeSlot},
    startup::{Renewable, UpstreamAuth},
};

/// The client's request body, checked for permissions and kept for failover.
pub(crate) type SendBody = FailoverBody<RequestBody<ClientBody>>;

/// Sends a [`SendBody`], read for upgrade checks in passing.
type UpstreamClient = Client<
    ConnectTimeout<HttpsConnector<ViaProxy<HttpConnector<Resolver>>>>,
    ScannedBody<Refusing<SendBody>>,
>;

/// These choose what a key bills, when it could bill more than one workspace,
/// organization or project: the operator's config decides that, not the
/// caller.
const WORKSPACE_ID: HeaderName = HeaderName::from_static("anthropic-workspace-id");
const OPENAI_ORGANIZATION: HeaderName = HeaderName::from_static("openai-organization");
const OPENAI_PROJECT: HeaderName = HeaderName::from_static("openai-project");
const ANTHROPIC_BETA: HeaderName = HeaderName::from_static("anthropic-beta");
/// Response headers that name the account of the provider key: the
/// operator's, which a gateway token's holder has no business knowing. In
/// passthrough the account is the caller's own, so they stay.
const ACCOUNT_HEADERS: [HeaderName; 4] = [
    HeaderName::from_static("anthropic-organization-id"),
    WORKSPACE_ID,
    OPENAI_ORGANIZATION,
    OPENAI_PROJECT,
];
/// Asked of the upstream instead of the caller's `accept-encoding`: Wye
/// reads usage, models, and tool calls from the response bytes it relays,
/// and Anthropic compresses responses (Brotli) when Claude Code asks for it.
/// Decompressing a copy would cost CPU per event and decoders for untrusted
/// input; an uncompressed response costs only bytes, and responses are small.
const IDENTITY: HeaderValue = HeaderValue::from_static("identity");

/// Headers that apply to a single connection and are never forwarded (RFC 9110 §7.6.1).
const HOP_BY_HOP: [HeaderName; 9] = [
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

/// Whether a proxy in front of Wye adds the request header `name`: where the
/// caller came from, or who signed in there, access tokens included. That is
/// for Wye, or for nobody, and not for a provider. Other proxies have other
/// names, and the documentation says to remove those there.
fn is_proxys(name: &str) -> bool {
    const NAMES: [&str; 4] = ["cookie", "forwarded", "via", "x-real-ip"];
    const PREFIXES: [&str; 8] = [
        "x-forwarded-",
        // oauth2-proxy
        "x-auth-request-",
        // AWS load balancers
        "x-amzn-oidc-",
        // Cloudflare Access
        "cf-access-",
        // Google's Identity-Aware Proxy
        "x-goog-iap-",
        "x-goog-authenticated-user-",
        // Azure App Service
        "x-ms-client-principal",
        "x-ms-token-",
    ];
    NAMES.contains(&name) || PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

/// Why an attempt got no response to relay.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ForwardError {
    /// The upstream gave no usable response.
    Upstream(UpstreamError),
    /// The request body broke the policy or the size limit, or failed,
    /// after forwarding began; the upstream request was aborted.
    Body(BodyRefusal),
}

/// HTTP/2 receive window per upstream stream: what one response may buffer
/// in Wye while its client is not reading (heap per stalled stream: 0.56 MB;
/// 2.2 MB at 1 MiB). It sustains about 5 MB/s per response at 50 ms round
/// trip, far above token pace; bulk relays cost ~10% more CPU per MB than
/// with 1 MiB.
const STREAM_WINDOW: u32 = 256 * 1024;
/// The largest HTTP/2 window, so the connection never limits: streams share
/// an upstream connection, and with a finite window a few clients that stop
/// reading fill it and stall every other stream on it. Buffering stays bounded
/// by `STREAM_WINDOW` per stream.
const CONNECTION_WINDOW: u32 = (1 << 31) - 1;

/// One upstream of a route, ready to forward to: its connections, address,
/// credential, and timeouts, resolved from the config.
pub(crate) struct Upstream {
    /// The route's name for it, in usage records.
    pub(crate) id: Arc<str>,
    /// The config's `workspace_id`, sent as `anthropic-workspace-id`.
    workspace: Option<HeaderValue>,
    /// Who serves it, for the usage record.
    pub(crate) provider: config::Provider,
    clients: ClientPool,
    scheme: Scheme,
    authority: Authority,
    path_prefix: Box<str>,
    pub(crate) auth: Renewable<UpstreamAuth>,
    response_header_timeout: Duration,
    stream_idle_timeout: Duration,
    /// TLS ALPN may pick HTTP/2, whose client drops request-body errors.
    may_use_http2: bool,
}

impl Upstream {
    /// `config`'s upstream, presenting `auth` and trusting `extra_roots`
    /// besides the built-in roots, and reached through `proxy` if that leads
    /// there; its pooled connections age by `clock`.
    pub(crate) fn new(
        config: &config::Upstream,
        auth: Renewable<UpstreamAuth>,
        extra_roots: &[CertificateDer<'static>],
        proxy: Option<Arc<Proxy>>,
        clock: &PoolClock,
    ) -> Result<Self, StartupError> {
        let mut http = HttpConnector::new_with_resolver(Resolver::new());
        http.enforce_http(false);
        // Per address; ConnectTimeout bounds the whole connect, TLS included.
        http.set_connect_timeout(Some(config.connect_timeout));
        http.set_nodelay(true);
        let http = ViaProxy::new(http, proxy);
        // Plain http is accepted by config validation only for loopback hosts.
        let protocols = HttpsConnectorBuilder::new()
            .with_tls_config(crate::tls::client_config(extra_roots)?)
            .https_or_http()
            .enable_http1();
        let https = ConnectTimeout::new(
            match config.http_version {
                config::UpstreamHttpVersion::Auto => protocols.enable_http2().wrap_connector(http),
                config::UpstreamHttpVersion::Http1 => protocols.wrap_connector(http),
            },
            config.connect_timeout,
        );
        Ok(Self {
            id: Arc::from(&*config.id),
            provider: config.provider,
            workspace: config
                .workspace_id
                .as_deref()
                .map(HeaderValue::from_str)
                .transpose()
                .map_err(|_| StartupError::InvalidHeader("workspace_id"))?,
            clients: ClientPool::new(|| {
                Client::builder(TokioExecutor::new())
                    .pool_timer(clock.clone())
                    .pool_idle_timeout(POOL_IDLE_TIMEOUT)
                    .http2_initial_stream_window_size(STREAM_WINDOW)
                    .http2_initial_connection_window_size(CONNECTION_WINDOW)
                    .build(https.clone())
            }),
            scheme: config.scheme.clone(),
            authority: config.authority.clone(),
            path_prefix: config.path_prefix.as_str().into(),
            auth,
            response_header_timeout: config.response_header_timeout,
            stream_idle_timeout: config.stream_idle_timeout,
            may_use_http2: config.scheme == Scheme::HTTPS
                && config.http_version == config::UpstreamHttpVersion::Auto,
        })
    }

    /// Forwards `req` to the same endpoint at this upstream, which can have
    /// another `path` for it, and returns the response with a streaming body.
    /// With an `upgrade` slot, the request body's upgrade-check findings land
    /// there.
    pub(crate) async fn forward(
        &self,
        req: Request<SendBody>,
        path: Option<&str>,
        upgrade: Option<UpgradeSlot>,
    ) -> Result<Response<UpstreamBody<Incoming>>, ForwardError> {
        let (mut parts, body) = req.into_parts();
        parts.uri = self.upstream_uri(&parts.uri, path)?;
        // TLS ALPN picks the upstream's protocol; this only resets the caller's
        // version so it cannot.
        parts.version = Version::HTTP_11;
        parts.extensions.clear();
        strip_hop_by_hop(&mut parts.headers);
        parts.headers.remove(HOST);
        parts.headers.insert(ACCEPT_ENCODING, IDENTITY);
        // The caller's headers carried the gateway token, in either
        // header: neither may reach the provider. With the operator's key,
        // the caller does not choose what it bills either.
        let auth = self.auth.get();
        let forwards_caller = matches!(auth, UpstreamAuth::ForwardCaller);
        if !forwards_caller {
            for name in [
                AUTHORIZATION,
                X_API_KEY,
                WORKSPACE_ID,
                OPENAI_ORGANIZATION,
                OPENAI_PROJECT,
            ] {
                parts.headers.remove(name);
            }
            drop_login_beta(&mut parts.headers);
            let names = parts.headers.keys().filter(|name| is_proxys(name.as_str()));
            for name in names.cloned().collect::<Vec<_>>() {
                parts.headers.remove(name);
            }
        }
        match auth {
            UpstreamAuth::ApiKey(key) => {
                parts.headers.insert(X_API_KEY, key);
            }
            UpstreamAuth::Bearer(value) => {
                parts.headers.insert(AUTHORIZATION, value);
            }
            UpstreamAuth::ForwardCaller | UpstreamAuth::None => {}
        }
        mark_credentials_sensitive(&mut parts.headers);
        if let Some(workspace) = &self.workspace {
            parts.headers.insert(WORKSPACE_ID, workspace.clone());
        }
        let refused = self.may_use_http2.then(RefusalSlot::default);
        let body = ScannedBody::new(Refusing::new(body, refused.clone()), upgrade);
        let req = Request::from_parts(parts, body);

        let (client, slot) = self.clients.acquire();
        let res = tokio::time::timeout(self.response_header_timeout, client.request(req))
            .await
            .map_err(|_| ForwardError::Upstream(UpstreamError::Timeout))?
            .map_err(|e| {
                let refusal = refused.as_ref().and_then(|r| r.get().copied());
                match refusal.or_else(|| body_refusal(&e)) {
                    Some(refusal) => ForwardError::Body(refusal),
                    None => ForwardError::Upstream(UpstreamError::of_request(&e)),
                }
            })?;

        let (mut parts, body) = res.into_parts();
        strip_hop_by_hop(&mut parts.headers);
        if !forwards_caller {
            for name in &ACCOUNT_HEADERS {
                parts.headers.remove(name);
            }
        }
        Ok(Response::from_parts(
            parts,
            UpstreamBody::new(body, self.stream_idle_timeout, slot),
        ))
    }

    /// This upstream's address for the endpoint and query the client `sent`,
    /// or for `path` in their place.
    fn upstream_uri(&self, sent: &Uri, path: Option<&str>) -> Result<Uri, ForwardError> {
        // The upstream's prefix has its version.
        let (path, query) = match path {
            Some(path) => (path, None),
            None => (api::unversioned(sent.path()), sent.query()),
        };
        let path_and_query = match sent.path_and_query() {
            // Cheap clone: `PathAndQuery` is backed by shared `Bytes`.
            Some(pq) if pq.path().strip_prefix(&*self.path_prefix) == Some(path) => pq.clone(),
            _ => {
                let (mark, query) = query.map_or(("", ""), |query| ("?", query));
                PathAndQuery::try_from(format!("{}{path}{mark}{query}", self.path_prefix))
                    .map_err(|_| ForwardError::Upstream(UpstreamError::Other))?
            }
        };
        Uri::builder()
            .scheme(self.scheme.clone())
            .authority(self.authority.clone())
            .path_and_query(path_and_query)
            .build()
            .map_err(|_| ForwardError::Upstream(UpstreamError::Other))
    }
}

/// Marks every credential the request carries upstream as never indexed, so
/// HTTP/2 header compression keeps it out of the table that all streams on
/// a connection share: one upstream connection carries requests from many
/// callers, and in passthrough each brings its own credential. Wye's own
/// provider keys are marked when they are read; this covers the caller's.
fn mark_credentials_sensitive(headers: &mut HeaderMap) {
    for name in [AUTHORIZATION, X_API_KEY] {
        if let Entry::Occupied(mut values) = headers.entry(name) {
            for value in values.iter_mut() {
                value.set_sensitive(true);
            }
        }
    }
}

/// Takes the beta of a login out of `anthropic-beta`. It means nothing without
/// the login, and Bedrock and Vertex AI refuse a request that has it. Claude
/// Code asks again without a beta that a provider refuses, but keeps this one.
fn drop_login_beta(headers: &mut HeaderMap) {
    let is_logins = |beta: &&str| beta.starts_with("oauth-");
    let lists = headers.get_all(ANTHROPIC_BETA);
    let betas = || {
        let lists = lists.iter().filter_map(|list| list.to_str().ok());
        lists.flat_map(|list| list.split(',')).map(str::trim)
    };
    if !betas().any(|beta| is_logins(&beta)) {
        return;
    }
    let rest: Vec<_> = betas().filter(|beta| !is_logins(beta)).collect();
    match HeaderValue::from_str(&rest.join(",")) {
        Ok(rest) if !rest.is_empty() => headers.insert(ANTHROPIC_BETA, rest),
        _ => headers.remove(ANTHROPIC_BETA),
    };
}

fn strip_hop_by_hop(headers: &mut HeaderMap) {
    // Allocates only when `Connection` names extra headers, which is rare.
    // Many clients send `keep-alive`, which is removed below in any case.
    let named: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|name| !name.eq_ignore_ascii_case("keep-alive"))
        .filter_map(|name| HeaderName::from_bytes(name.as_bytes()).ok())
        .collect();
    for name in named.iter().chain(HOP_BY_HOP.iter()) {
        headers.remove(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_hop_by_hop_and_connection_named_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONNECTION,
            HeaderValue::from_static("keep-alive, x-private"),
        );
        headers.insert("keep-alive", HeaderValue::from_static("timeout=5"));
        headers.insert("x-private", HeaderValue::from_static("1"));
        headers.insert(TRANSFER_ENCODING, HeaderValue::from_static("chunked"));
        headers.insert("anthropic-beta", HeaderValue::from_static("a,b"));
        strip_hop_by_hop(&mut headers);
        assert_eq!(headers.len(), 1);
        assert_eq!(headers["anthropic-beta"], "a,b");
    }

    #[test]
    fn a_callers_credential_is_never_indexed_upstream() {
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer caller"));
        headers.append(X_API_KEY, HeaderValue::from_static("sk-one"));
        headers.append(X_API_KEY, HeaderValue::from_static("sk-two"));
        headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
        mark_credentials_sensitive(&mut headers);
        assert!(headers[AUTHORIZATION].is_sensitive());
        assert!(
            headers
                .get_all(X_API_KEY)
                .iter()
                .all(HeaderValue::is_sensitive)
        );
        // Other headers stay compressible.
        assert!(!headers["anthropic-version"].is_sensitive());
    }
}
