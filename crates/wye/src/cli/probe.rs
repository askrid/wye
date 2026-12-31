//! `wye probe <url>`: a one-shot health check for container images without
//! `curl` (for example a Docker `HEALTHCHECK` against `/readyz`), and the
//! check `wye run` makes before it starts a program.

use std::{
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    path::Path,
    time::Duration,
};

use bytes::Bytes;
use gateway_core::config::{DEFAULT_LISTEN, is_loopback_host};
use http::{Method, Request, Response, Uri, header::CONTENT_LENGTH};
use http_body_util::{BodyExt, Empty};
use hyper_rustls::HttpsConnector;
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use rustls::pki_types::CertificateDer;
use serde::Deserialize;

use super::{Env, Error, Exit, args::Parsed, emit, files, paint::Paint};

/// Each check, the connection included, must finish within this.
const TIMEOUT: Duration = Duration::from_secs(5);

/// `wye probe`: the URL that answered 2xx, printed; else why none did, with
/// what to run when the default gateway did not answer.
pub fn run(parsed: &Parsed<'_>, env: &impl Env) -> Result<Exit, Error> {
    let given = parsed.positional.first().copied();
    let url = gateway_url(given, env);
    let checked = blocking(&url).map_err(|why| match given {
        Some(_) => why,
        None => no_gateway(&url, &why, "`wye probe <url>`", env),
    })?;
    emit(&format!("{checked}: {}\n", Paint::stdout().green("ok")));
    Ok(Exit::Done)
}

/// The gateway to use: `url` (`--url`), else `$WYE_URL`, else the one this
/// machine's config describes.
pub fn gateway_url(url: Option<&str>, env: &impl Env) -> String {
    url.map(str::to_owned)
        .or_else(|| env.var("WYE_URL"))
        .unwrap_or_else(|| local_url(listen(env)))
        .trim_end_matches('/')
        .to_owned()
}

/// The URL of a gateway listening on `listen`, from this machine.
pub(super) fn local_url(listen: SocketAddr) -> String {
    let ip = match listen.ip() {
        ip if ip.is_unspecified() && ip.is_ipv4() => Ipv4Addr::LOCALHOST.into(),
        ip if ip.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
        ip => ip,
    };
    format!("http://{}", SocketAddr::new(ip, listen.port()))
}

/// `server.listen` of the config in the home directory, or the default. A
/// mistake elsewhere in the config is no reason not to find a gateway that
/// is running.
fn listen(env: &impl Env) -> SocketAddr {
    #[derive(Deserialize)]
    struct Config {
        server: Server,
    }
    #[derive(Deserialize)]
    struct Server {
        listen: SocketAddr,
    }
    files::in_home(files::CONFIG_FILE, "", env)
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| toml::from_str::<Config>(&text).ok())
        .map_or(DEFAULT_LISTEN, |config| config.server.listen)
}

/// Why nothing answered at `gateway`, and what to run: a gateway on this
/// machine is started, after `wye init` when there is no config to start it
/// with; another is named with `another`.
pub fn no_gateway(gateway: &str, why: &str, another: &str, env: &impl Env) -> String {
    // No config at all: not one in the home, nor a ./wye.toml to name.
    let unconfigured = !files::in_home(files::CONFIG_FILE, "", env)
        .is_ok_and(|config| config.exists())
        && !Path::new(files::CONFIG_FILE).exists();
    let next = if !on_this_machine(gateway) {
        format!("name another with {another}")
    } else if unconfigured {
        format!(
            "set one up with `wye init`, then `wye service install`; or name another \
             with {another}"
        )
    } else {
        format!(
            "start one with `wye service install` or `wye serve`, or name another with \
             {another}"
        )
    };
    format!("no gateway at {gateway} ({why}); {next}")
}

/// Whether the gateway at base URL `gateway` is on this machine: its host
/// is a loopback one.
pub(super) fn on_this_machine(gateway: &str) -> bool {
    gateway
        .parse::<Uri>()
        .is_ok_and(|uri| uri.host().is_some_and(is_loopback_host))
}

/// [`probe`], for a command with no runtime of its own.
pub fn blocking(url: &str) -> Result<String, String> {
    super::current_thread()
        .map_err(|e| e.to_string())?
        .block_on(probe(url))
}

/// Whether a gateway answers at base URL `gateway`, which may have a path.
pub(super) fn gateway_answers(gateway: &str) -> Result<String, String> {
    super::current_thread()
        .map_err(|e| e.to_string())?
        .block_on(async { Checker::new(&[])?.gateway(gateway).await })
}

/// `GET url` over HTTP or HTTPS (built-in web PKI roots); `Ok` with the URL
/// asked for a 2xx response within the timeout. A URL without a path names a
/// gateway, whose health endpoint is asked: its `/` serves nothing.
pub async fn probe(url: &str) -> Result<String, String> {
    Checker::new(&[])?.probe(url).await
}

/// An HTTP and HTTPS client for checks, built once for any number of them.
pub(super) struct Checker(Client<HttpsConnector<HttpConnector>, Empty<Bytes>>);

impl Checker {
    /// A checker that trusts the built-in web PKI roots and `roots`.
    pub(super) fn new(roots: &[CertificateDer<'static>]) -> Result<Self, String> {
        let https = crate::tls::https_connector(roots).map_err(|e| e.to_string())?;
        Ok(Self(Client::builder(TokioExecutor::new()).build(https)))
    }

    /// The answer to `method uri`, read to its end within [`TIMEOUT`]; else
    /// why there is none.
    pub(super) async fn ask(&self, method: Method, uri: Uri) -> Result<Response<Bytes>, String> {
        let mut request = Request::builder().uri(uri);
        if method == Method::POST {
            // Without it some servers answer 411, whatever the path.
            request = request.header(CONTENT_LENGTH, 0);
        }
        let request = request
            .method(method)
            .body(Empty::new())
            .map_err(|e| e.to_string())?;
        tokio::time::timeout(TIMEOUT, async {
            let res = self
                .0
                .request(request)
                .await
                .map_err(|e| crate::error_chain(&e))?;
            let (head, body) = res.into_parts();
            let body = body.collect().await.map_err(|e| e.to_string())?;
            Ok(Response::from_parts(head, body.to_bytes()))
        })
        .await
        .map_err(|_| format!("no response within {}s", TIMEOUT.as_secs()))?
    }

    /// [`probe`], with this checker.
    pub(super) async fn probe(&self, url: &str) -> Result<String, String> {
        let uri = http_uri(url)?;
        if uri.path() == "/" && uri.query().is_none() {
            return self.gateway(url).await;
        }
        self.get(url, uri).await?;
        Ok(url.to_owned())
    }

    /// Asks the gateway at base URL `gateway` for its health; the URL asked.
    async fn gateway(&self, gateway: &str) -> Result<String, String> {
        let url = format!("{}{}", gateway.trim_end_matches('/'), crate::HEALTH_PATH);
        let body = self.get(&url, http_uri(&url)?).await?;
        // Wye's answer is empty. On this machine the port may be another
        // program's, and many development servers have a page for every path.
        if on_this_machine(gateway) && !body.is_empty() {
            return Err(format!("{url}: answered by a program other than Wye"));
        }
        Ok(url)
    }

    /// The body of a 2xx answer to `GET uri`, which errors call `url`.
    async fn get(&self, url: &str, uri: Uri) -> Result<Bytes, String> {
        let answer = self
            .ask(Method::GET, uri)
            .await
            .map_err(|e| format!("{url}: {e}"))?;
        if answer.status().is_success() {
            Ok(answer.into_body())
        } else {
            Err(format!("{url}: {}", answer.status()))
        }
    }
}

/// `url` parsed, if it is one of HTTP.
fn http_uri(url: &str) -> Result<Uri, String> {
    let uri: Uri = url.parse().map_err(|_| format!("{url}: not a valid URL"))?;
    match uri.scheme_str() {
        Some("http" | "https") => Ok(uri),
        _ => Err(format!(
            "{url}: the URL must start with http:// or https://"
        )),
    }
}
