//! The gateway that a command talks to: where it is, and whether it answers.
//! `wye check` asks the providers with the same client.

use std::{
    error::Error,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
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
pub fn answers(gateway: &str) -> Result<(), String> {
    let url = format!("{gateway}{}", crate::HEALTH_PATH);
    let uri: Uri = url.parse().map_err(|_| format!("{url}: not a valid URL"))?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) {
        return Err(format!(
            "{url}: the URL must start with http:// or https://"
        ));
    }
    let answer = ask(Request::get(uri)).map_err(|why| format!("{gateway}: {why}"))?;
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
pub fn accepts(gateway: &str, token: &str) -> Result<bool, String> {
    let request = Request::get(format!("{gateway}/v1/models"))
        .header(AUTHORIZATION, format!("Bearer {token}"));
    Ok(ask(request)?.status() != StatusCode::UNAUTHORIZED)
}

/// The answer to a single request.
fn ask(request: request::Builder) -> Result<Response<Bytes>, String> {
    let runtime = super::current_thread().map_err(|e| e.to_string())?;
    runtime.block_on(async { Checker::new(&[])?.ask(request).await })
}

/// An HTTP and HTTPS client for checks, built once for any number of them.
pub struct Checker(Client<HttpsConnector<HttpConnector>, Empty<Bytes>>);

impl Checker {
    /// A checker that trusts the built-in web PKI roots and `roots`.
    pub fn new(roots: &[CertificateDer<'static>]) -> Result<Self, String> {
        let https = crate::tls::https_connector(roots).map_err(|e| e.to_string())?;
        Ok(Self(Client::builder(TokioExecutor::new()).build(https)))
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
            let res = self.0.request(request).await.map_err(|e| {
                if refused(&e) {
                    "nothing listens there".to_owned()
                } else {
                    crate::error_chain(&e)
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
        let why = answers("ftp://127.0.0.1").unwrap_err();
        assert!(why.contains("http:// or https://"), "{why}");
        assert!(answers("a b").unwrap_err().contains("not a valid URL"));
    }
}
