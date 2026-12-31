//! The way out through a proxy, as companies have one. The proxy opens a
//! tunnel to the provider, and TLS runs inside it from Wye to the provider,
//! so the proxy learns the provider's name and nothing of a request.

use std::{
    error::Error,
    fmt,
    future::Future,
    net::IpAddr,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use gateway_core::config::is_loopback_host;
use http::{HeaderValue, StatusCode, Uri, uri::Scheme};
use hyper_util::rt::TokioIo;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};
use tower_service::Service;

use crate::{BoxError, error_chain, startup::percent_decoded};

/// The variable that names the proxy, and the one that lists what is reached
/// without it. Programs read both in lower case too, and so does Wye.
const PROXY: &str = "HTTPS_PROXY";
const NO_PROXY: &str = "NO_PROXY";

/// curl and the agents say what they are too, and a proxy may have rules for
/// it.
const USER_AGENT: &str = concat!("wye/", env!("CARGO_PKG_VERSION"));

/// The most a proxy may say before the tunnel is open.
const MAX_ANSWER: usize = 8 * 1024;

/// The variables that name the proxy in `env`, for a program that is to use
/// the same one. Empty without a proxy.
pub(crate) fn variables(env: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, String)> {
    let value = |name: &'static str, tidy: fn(&str) -> String| {
        [name, &name.to_ascii_lowercase()]
            .into_iter()
            .filter_map(|spelling| Some(tidy(&env(spelling)?)))
            .find(|value| !value.is_empty())
            .map(|value| (name, value))
    };
    let proxy = value(PROXY, |url| url.trim().to_owned());
    let hosts = proxy.is_some().then(|| {
        // Commas separate them, or spaces, or both.
        value(NO_PROXY, |list| {
            let hosts = list.split(|c: char| c == ',' || c.is_whitespace());
            hosts
                .filter(|host| !host.is_empty())
                .collect::<Vec<_>>()
                .join(",")
        })
    });
    proxy.into_iter().chain(hosts.flatten()).collect()
}

/// The proxy that leads to `https` addresses.
#[derive(Debug, Clone)]
pub struct Proxy {
    /// Its address, without the login.
    address: Uri,
    /// The `Proxy-Authorization` that its URL asks for.
    login: Option<HeaderValue>,
    /// What is reached without it: hosts, the domains above them, IP
    /// addresses, and networks.
    direct: Vec<String>,
}

impl Proxy {
    /// The proxy that `env` names, if it names one.
    pub fn from_env(env: impl Fn(&str) -> Option<String>) -> Result<Option<Arc<Self>>, String> {
        let mut variables = variables(env).into_iter().map(|(_, value)| value);
        let Some(url) = variables.next() else {
            return Ok(None);
        };
        let direct = variables.next().unwrap_or_default();
        Self::new(&url, &direct).map(|proxy| Some(Arc::new(proxy)))
    }

    /// The errors leave out the URL, which may have a password in it.
    fn new(url: &str, direct: &str) -> Result<Self, String> {
        let invalid = || format!("${PROXY} isn't an address like http://proxy.example:3128");
        let (scheme, rest) = url.split_once("://").unwrap_or(("http", url));
        if !scheme.bytes().all(|b| b.is_ascii_alphanumeric())
            || rest.contains(|c: char| c.is_whitespace() || c.is_control())
        {
            return Err(invalid());
        }
        if !scheme.eq_ignore_ascii_case("http") {
            return Err(format!(
                "${PROXY} begins with {scheme}://, and Wye can use a proxy only at an http:// \
                 address"
            ));
        }
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let (login, host) = match host.rsplit_once('@') {
            Some((login, host)) => (Some(login), host),
            None => (None, host),
        };
        let address: Uri = format!("http://{host}/").parse().map_err(|_| invalid())?;
        // A port that isn't one reads as none, which would be 80.
        let has_port = address.port_u16().is_some_and(|port| port != 0);
        if address.host().is_none_or(str::is_empty) || (!has_port && address.host() != Some(host)) {
            return Err(invalid());
        }
        let login = login.map(|login| {
            let mut login = percent_decoded(login);
            if !login.contains(&b':') {
                login.push(b':');
            }
            HeaderValue::from_str(&format!("Basic {}", STANDARD.encode(login)))
        });
        let mut login = login.transpose().map_err(|_| invalid())?;
        if let Some(login) = &mut login {
            login.set_sensitive(true);
        }
        Ok(Self {
            address,
            login,
            direct: direct
                .split_terminator(',')
                .map(str::to_ascii_lowercase)
                .collect(),
        })
    }

    /// Whether the connection to `to` goes through the proxy. Plain http is
    /// for this machine, where no proxy leads.
    pub(crate) fn leads_to(&self, to: &Uri) -> bool {
        let host = to.host().unwrap_or_default();
        to.scheme() == Some(&Scheme::HTTPS)
            && !is_loopback_host(host)
            && !self.direct.iter().any(|entry| covers(entry, host))
    }
}

/// Its address, without the login.
impl fmt::Display for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.address.to_string().trim_end_matches('/'))
    }
}

/// Whether `entry` of `NO_PROXY`, in lower case, covers `host`. A name covers
/// itself and every name below it, whether it begins with `.`, `*.` or
/// neither, and `*` covers all.
fn covers(entry: &str, host: &str) -> bool {
    let entry = entry.trim_start_matches('*').trim_start_matches('.');
    if entry.is_empty() {
        return true;
    }
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    match host.parse() {
        Ok(ip) => in_network(ip, entry.trim_matches(['[', ']'])),
        Err(_) => host
            .strip_suffix(entry)
            .is_some_and(|below| below.is_empty() || below.ends_with('.')),
    }
}

/// Whether `ip` is the address `network`, or in it, as in `10.0.0.0/8`.
fn in_network(ip: IpAddr, network: &str) -> bool {
    let (base, bits) = match network.split_once('/') {
        Some((base, bits)) => (base, bits.parse().ok()),
        None => (network, Some(128)),
    };
    let (Ok(base), Some(bits)) = (base.parse(), bits) else {
        return false;
    };
    // What the two have in common, in bits from the left.
    let shared = match (ip, base) {
        (IpAddr::V4(ip), IpAddr::V4(base)) => (ip.to_bits() ^ base.to_bits()).leading_zeros(),
        (IpAddr::V6(ip), IpAddr::V6(base)) => (ip.to_bits() ^ base.to_bits()).leading_zeros(),
        _ => return false,
    };
    ip == base || shared >= bits
}

/// `inner`, which opens TCP connections, with a tunnel through the proxy to
/// every host that the proxy leads to.
#[derive(Clone)]
pub(crate) struct ViaProxy<C> {
    inner: C,
    proxy: Option<Arc<Proxy>>,
}

impl<C> ViaProxy<C> {
    pub(crate) fn new(inner: C, proxy: Option<Arc<Proxy>>) -> Self {
        Self { inner, proxy }
    }
}

impl<C> Service<Uri> for ViaProxy<C>
where
    C: Service<Uri, Response = TokioIo<TcpStream>>,
    C::Future: Send + 'static,
    C::Error: Into<BoxError>,
{
    type Response = C::Response;
    type Error = BoxError;
    // Boxed: once per new connection, never per request.
    type Future = Pin<Box<dyn Future<Output = Result<C::Response, BoxError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        self.inner.poll_ready(cx).map_err(Into::into)
    }

    fn call(&mut self, to: Uri) -> Self::Future {
        let Some(proxy) = self.proxy.clone().filter(|proxy| proxy.leads_to(&to)) else {
            let connecting = self.inner.call(to);
            return Box::pin(async move { connecting.await.map_err(Into::into) });
        };
        let connecting = self.inner.call(proxy.address.clone());
        Box::pin(async move {
            let opened = async {
                let mut stream = connecting
                    .await
                    .map_err(|e| format!("can't be reached: {}", error_chain(&*e.into())))?;
                open_tunnel(stream.inner_mut(), &to, proxy.login.as_ref()).await?;
                Ok(stream)
            };
            opened
                .await
                .map_err(|why: String| NoTunnel(format!("the proxy {proxy} {why}")).into())
        })
    }
}

/// Asks the proxy at the other end of `stream` for a tunnel to `to`; else
/// what the proxy did instead. In TLS the client speaks first, so nothing of
/// what the provider says can follow the proxy's answer.
async fn open_tunnel(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    to: &Uri,
    login: Option<&HeaderValue>,
) -> Result<(), String> {
    let host = to.host().unwrap_or_default();
    let port = to.port_u16().unwrap_or(443);
    let mut ask = format!(
        "CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\nUser-Agent: {USER_AGENT}\r\n"
    )
    .into_bytes();
    if let Some(login) = login {
        ask.extend_from_slice(b"Proxy-Authorization: ");
        ask.extend_from_slice(login.as_bytes());
        ask.extend_from_slice(b"\r\n");
    }
    ask.extend_from_slice(b"\r\n");
    let broke = |e: std::io::Error| format!("broke the connection: {e}");
    stream.write_all(&ask).await.map_err(broke)?;
    let mut answer = Vec::with_capacity(512);
    while !answer.windows(4).any(|end| end == b"\r\n\r\n") {
        if answer.len() > MAX_ANSWER || stream.read_buf(&mut answer).await.map_err(broke)? == 0 {
            return Err("closed the connection, or didn't answer as an HTTP proxy does".into());
        }
    }
    // `HTTP/1.1 200 Connection established`, whose text is the proxy's own.
    let status = answer
        .strip_prefix(b"HTTP/1.")
        .and_then(|rest| rest.get(2..5))
        .and_then(|code| StatusCode::from_bytes(code).ok());
    match status {
        Some(status) if status.is_success() => Ok(()),
        Some(status) => Err(format!("answered {status}")),
        None => Err("didn't answer as an HTTP proxy does".into()),
    }
}

/// Why there is no tunnel, as a sentence about the proxy.
#[derive(Debug)]
pub(crate) struct NoTunnel(String);

impl fmt::Display for NoTunnel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for NoTunnel {}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(vars: &[(&str, &str)]) -> Result<Option<Arc<Proxy>>, String> {
        Proxy::from_env(|name| {
            let found = vars.iter().find(|(var, _)| *var == name);
            found.map(|(_, value)| (*value).to_owned())
        })
    }

    #[test]
    fn the_environment_names_the_proxy() {
        for (url, address, login) in [
            (
                "http://proxy.example:3128",
                "http://proxy.example:3128",
                None,
            ),
            ("HTTP://proxy.example/", "http://proxy.example", None),
            // As curl reads it.
            ("127.0.0.1:7890", "http://127.0.0.1:7890", None),
            ("http://[::1]:3128", "http://[::1]:3128", None),
            // `alice:p@ss`, `alice` alone, and a password with everything.
            (
                "http://alice:p%40ss@proxy.example:3128",
                "http://proxy.example:3128",
                Some("Basic YWxpY2U6cEBzcw=="),
            ),
            (
                "http://alice@proxy.example:3128",
                "http://proxy.example:3128",
                Some("Basic YWxpY2U6"),
            ),
            (
                "alice:a:b@c$'@proxy.example:3128",
                "http://proxy.example:3128",
                Some("Basic YWxpY2U6YTpiQGMkJw=="),
            ),
        ] {
            for name in ["HTTPS_PROXY", "https_proxy"] {
                let proxy = named(&[(name, url)]).unwrap().unwrap();
                assert_eq!(proxy.to_string(), address);
                let sent = proxy.login.as_ref().map(|login| login.to_str().unwrap());
                assert_eq!(sent, login, "{url}");
                assert!(!format!("{proxy:?}").contains("Basic"), "{proxy:?}");
            }
        }
        for none in [
            &[][..],
            &[("HTTPS_PROXY", "")],
            // That one is for plain http.
            &[("HTTP_PROXY", "http://proxy.example:3128")],
            &[("NO_PROXY", "corp.example")],
        ] {
            assert!(named(none).unwrap().is_none(), "{none:?}");
        }
        let socks = named(&[("HTTPS_PROXY", "socks5://a:secret@127.0.0.1:1080")]).unwrap_err();
        assert!(
            socks.starts_with("$HTTPS_PROXY begins with socks5://, "),
            "{socks}"
        );
        for odd in [
            "http://",
            "http://:3128",
            "http://a:secret@",
            "http://a:secret@proxy.example:99999",
            "http://a:secret@proxy example",
            "http://a:secret@proxy.example:port",
            "a:secret://b@proxy.example:3128",
        ] {
            let why = named(&[("HTTPS_PROXY", odd)]).unwrap_err();
            assert!(
                why.starts_with("$HTTPS_PROXY isn't an address like "),
                "{odd}: {why}"
            );
            assert!(!why.contains("secret"), "{why}");
        }
    }

    #[test]
    fn some_hosts_are_reached_without_the_proxy() {
        let through = |direct: &str, to: &str| {
            let vars = [
                ("HTTPS_PROXY", "http://proxy.example:3128"),
                ("no_proxy", direct),
            ];
            named(&vars)
                .unwrap()
                .unwrap()
                .leads_to(&to.parse().unwrap())
        };
        for (direct, to) in [
            ("", "https://api.anthropic.com/v1/messages"),
            ("anthropic.co, thropic.com", "https://api.anthropic.com"),
            ("api.anthropic.com.example", "https://api.anthropic.com"),
            ("10.0.0.0/8,10.1.2.3/x", "https://11.1.2.3"),
            ("10.0.0.0/8", "https://ten.example"),
            ("fd00::/8,0.0.0.0/0", "https://[fe80::1]"),
        ] {
            assert!(through(direct, to), "{direct:?} {to}");
        }
        for (direct, to) in [
            // Never this machine, and never without TLS.
            ("", "https://127.0.0.1:8443"),
            ("", "https://localhost"),
            ("", "http://collector.example:4318"),
            ("*", "https://api.anthropic.com"),
            ("a.example api.anthropic.com", "https://api.anthropic.com"),
            ("Anthropic.com", "https://API.anthropic.com:443"),
            (".anthropic.com", "https://api.anthropic.com"),
            ("*.anthropic.com", "https://api.anthropic.com"),
            ("10.1.2.3", "https://10.1.2.3:8443"),
            ("10.0.0.0/8", "https://10.1.2.3"),
            ("0.0.0.0/0", "https://10.1.2.3"),
            ("fd00::/8", "https://[fd12::1]"),
            ("[fd12::1]", "https://[fd12::1]"),
        ] {
            assert!(!through(direct, to), "{direct:?} {to}");
        }
    }

    /// What `open_tunnel` makes of a proxy that says `answer`, and what it
    /// had asked.
    async fn tunnel(to: &str, answer: &[u8]) -> (Result<(), String>, String) {
        let (mut wye, mut proxy) = tokio::io::duplex(64 * 1024);
        proxy.write_all(answer).await.unwrap();
        proxy.shutdown().await.unwrap();
        let login = HeaderValue::from_static("Basic YTpi");
        let opened = open_tunnel(&mut wye, &to.parse().unwrap(), Some(&login)).await;
        drop(wye);
        let mut asked = String::new();
        proxy.read_to_string(&mut asked).await.unwrap();
        (opened, asked)
    }

    #[tokio::test]
    async fn the_proxy_is_asked_for_a_tunnel() {
        let opened = b"HTTP/1.1 200 Connection established\r\nvia: proxy\r\n\r\n";
        assert_eq!(
            tunnel("https://api.example/v1/messages", opened).await,
            (
                Ok(()),
                format!(
                    "CONNECT api.example:443 HTTP/1.1\r\nHost: api.example:443\r\n\
                     User-Agent: {USER_AGENT}\r\nProxy-Authorization: Basic YTpi\r\n\r\n"
                )
            )
        );
        let (opened, asked) = tunnel("https://[fd12::1]:8443", b"HTTP/1.0 200 OK\r\n\r\n").await;
        assert_eq!(opened, Ok(()));
        assert!(
            asked.starts_with("CONNECT [fd12::1]:8443 HTTP/1.1\r\n"),
            "{asked}"
        );

        let endless = vec![b'x'; 2 * MAX_ANSWER];
        for (answer, expected) in [
            (
                &b"HTTP/1.1 403 Blocked by policy\r\n\r\n<html>"[..],
                "answered 403 Forbidden",
            ),
            (
                b"HTTP/1.1 407 authenticationrequired\r\nProxy-Authenticate: NTLM\r\n\r\n",
                "answered 407 Proxy Authentication Required",
            ),
            (
                b"SSH-2.0-not-http\r\n\r\n",
                "didn't answer as an HTTP proxy does",
            ),
            (b"HTTP/1.1 200 OK\r\n", "closed the connection, or didn't "),
            (b"", "closed the connection, or didn't "),
            (&endless, "closed the connection, or didn't "),
        ] {
            let (refused, _) = tunnel("https://api.example", answer).await;
            let why = refused.unwrap_err();
            assert!(why.starts_with(expected), "{why}");
        }
    }
}
