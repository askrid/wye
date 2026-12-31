//! The gateway that a command talks to: where it is, and whether it answers.
//! `wye check` asks the providers with the same client.

use std::{
    error::Error,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use bytes::Bytes;
use gateway_core::config::{DEFAULT_LISTEN, is_loopback_host};
use http::{
    HeaderValue, Method, Request, Response, StatusCode, Uri,
    header::{AUTHORIZATION, CONTENT_LENGTH},
    request,
};
use http_body_util::{BodyExt, Empty};
use hyper_rustls::HttpsConnector;
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use rustls::pki_types::CertificateDer;
use serde::Deserialize;

use super::{Env, files};
use crate::proxy::{Proxy, ViaProxy};

/// Each check, the connection included, must finish within this.
const TIMEOUT: Duration = Duration::from_secs(5);

/// The gateway to use: the one that `$WYE_URL` names, else this machine's.
pub fn gateway_url(env: &impl Env) -> String {
    env.var("WYE_URL")
        .map_or_else(|| own_url(env), |url| url.trim_end_matches('/').to_owned())
}

/// The gateway on this machine, at the address in its config. A mistake
/// elsewhere in the config is no reason not to find a gateway that runs.
pub fn own_url(env: &impl Env) -> String {
    #[derive(Deserialize)]
    struct Config {
        server: Server,
    }
    #[derive(Deserialize)]
    struct Server {
        listen: SocketAddr,
    }
    let listen = files::in_home(files::CONFIG_FILE, env)
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| toml::from_str::<Config>(&text).ok())
        .map_or(DEFAULT_LISTEN, |config| config.server.listen);
    local_url(listen)
}

/// The URL of a gateway listening on `listen`, from this machine.
pub fn local_url(listen: SocketAddr) -> String {
    let ip = match listen.ip() {
        ip if ip.is_unspecified() && ip.is_ipv4() => Ipv4Addr::LOCALHOST.into(),
        ip if ip.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
        ip => ip,
    };
    format!("http://{}", SocketAddr::new(ip, listen.port()))
}

/// Whether the gateway at base URL `gateway` is on this machine: its host
/// is a loopback one.
pub fn on_this_machine(gateway: &str) -> bool {
    gateway
        .parse::<Uri>()
        .is_ok_and(|uri| uri.host().is_some_and(is_loopback_host))
}

/// Whether a gateway answers at base URL `gateway`, which may have a path;
/// else why it doesn't.
pub fn answers(gateway: &str, env: &impl Env) -> Result<(), String> {
    let url = format!("{gateway}{}", crate::HEALTH_PATH);
    let uri: Uri = url.parse().map_err(|_| format!("{url}: not a valid URL"))?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) {
        return Err(format!(
            "{url}: the URL must start with http:// or https://"
        ));
    }
    let answer = ask(gateway, Request::get(uri), env).map_err(|why| format!("{gateway}: {why}"))?;
    if !answer.status().is_success() {
        return Err(format!("{url}: {}", answer.status()));
    }
    // Wye's answer is empty. On this machine the port may be another
    // program's, and many development servers have a page for every path.
    if on_this_machine(gateway) && !answer.body().is_empty() {
        return Err(format!("{gateway}: another program answers there"));
    }
    Ok(())
}

/// Whether the gateway at base URL `gateway` accepts `token`. One without
/// `[auth]` accepts any.
pub fn accepts(gateway: &str, token: &str, env: &impl Env) -> Result<bool, String> {
    let request = Request::get(format!("{gateway}{}", crate::HEALTH_PATH))
        .header(AUTHORIZATION, format!("Bearer {token}"));
    Ok(ask(gateway, request, env)?.status() != StatusCode::UNAUTHORIZED)
}

/// The answer of `gateway` to a single request.
fn ask(
    gateway: &str,
    request: request::Builder,
    env: &impl Env,
) -> Result<Response<Bytes>, String> {
    // One on this machine is found even if the proxy's variable is wrong.
    let proxy = if on_this_machine(gateway) {
        None
    } else {
        Proxy::from_env(env)?
    };
    let runtime = super::current_thread().map_err(|e| e.to_string())?;
    runtime.block_on(async { Checker::new(&[], proxy)?.ask(request).await })
}

/// An HTTP and HTTPS client for checks, built once for any number of them.
pub struct Checker {
    client: Client<HttpsConnector<ViaProxy<HttpConnector>>, Empty<Bytes>>,
    proxy: Option<Arc<Proxy>>,
}

impl Checker {
    /// A checker that trusts the built-in web PKI roots and `roots`, and goes
    /// through `proxy` where it leads.
    pub fn new(
        roots: &[CertificateDer<'static>],
        proxy: Option<Arc<Proxy>>,
    ) -> Result<Self, String> {
        let https = crate::tls::https_connector(roots, proxy.clone()).map_err(|e| e.to_string())?;
        Ok(Self {
            client: Client::builder(TokioExecutor::new()).build(https),
            proxy,
        })
    }

    /// The proxy on the way to `uri`, if there is one.
    pub fn proxy_to(&self, uri: &Uri) -> Option<&Proxy> {
        self.proxy.as_deref().filter(|proxy| proxy.leads_to(uri))
    }

    /// The answer to `request`, which has no body, read to its end within
    /// [`TIMEOUT`]; else why there is none.
    pub async fn ask(&self, request: request::Builder) -> Result<Response<Bytes>, String> {
        let mut request = request.body(Empty::new()).map_err(|e| e.to_string())?;
        if request.method() == Method::POST {
            // Without it some servers answer 411, whatever the path.
            let none = HeaderValue::from_static("0");
            request.headers_mut().insert(CONTENT_LENGTH, none);
        }
        tokio::time::timeout(TIMEOUT, async {
            let res = self.client.request(request).await.map_err(|e| {
                if refused(&e) {
                    "nothing listens there".to_owned()
                } else {
                    // Its own text is "client error (Connect)", as for all.
                    e.source().map_or_else(|| e.to_string(), crate::error_chain)
                }
            })?;
            let (head, body) = res.into_parts();
            let body = body.collect().await.map_err(|e| e.to_string())?;
            Ok(Response::from_parts(head, body.to_bytes()))
        })
        .await
        .map_err(|_| format!("no response within {}s", TIMEOUT.as_secs()))?
    }
}

/// Whether a request failed because nothing listens at the address.
fn refused(error: &(dyn Error + 'static)) -> bool {
    std::iter::successors(Some(error), |&error| error.source())
        .filter_map(|error| error.downcast_ref::<std::io::Error>())
        .any(|error| error.kind() == std::io::ErrorKind::ConnectionRefused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gateway_is_asked_on_this_machine() {
        for (listen, url) in [
            ("0.0.0.0:8080", "http://127.0.0.1:8080"),
            ("[::]:9000", "http://[::1]:9000"),
            ("127.0.0.1:9930", "http://127.0.0.1:9930"),
        ] {
            assert_eq!(local_url(listen.parse().unwrap()), url);
        }
    }

    #[test]
    fn a_url_is_one_of_http() {
        let answers = |gateway| answers(gateway, &|_: &str| None).unwrap_err();
        let why = answers("ftp://127.0.0.1");
        assert!(why.contains("http:// or https://"), "{why}");
        assert!(answers("a b").contains("not a valid URL"));
    }

    /// A proxy that Wye can't use matters only on the way to another machine.
    #[test]
    fn a_gateway_here_is_found_whatever_the_proxy() {
        let env = |name: &str| (name == "HTTPS_PROXY").then(|| "socks5://127.0.0.1:1".to_owned());
        // Nothing listens on that port.
        let why = answers("http://127.0.0.1:9", &env).unwrap_err();
        assert_eq!(why, "http://127.0.0.1:9: nothing listens there");
        let why = answers("https://wye.example", &env).unwrap_err();
        assert!(why.contains("$HTTPS_PROXY begins with socks5://"), "{why}");
    }
}
