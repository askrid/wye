//! The gateway that a command talks to: where it is, and whether it answers.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use bytes::Bytes;
use gateway_core::{
    config::{DEFAULT_LISTEN, ProviderKey, is_loopback_host},
    route::RouteId,
};
use http::{Request, Response, StatusCode, Uri, header::AUTHORIZATION, request};
use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, pem::PemObject},
};
use serde::Deserialize;

use super::{Env, files};
use crate::{
    fetch::{self, Fetcher},
    proxy::Proxy,
};

/// Where the programs that `wye run` starts look for the file of a CA that
/// isn't public.
const CA_FILES: [&str; 2] = ["NODE_EXTRA_CA_CERTS", "SSL_CERT_FILE"];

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

/// Whether the gateway at base URL `gateway` has what each provider of `route`
/// wants, so that a program's own login or key is of no use there. It's known
/// of the one on this machine, from its config.
pub fn has_keys(gateway: &str, route: RouteId, env: &impl Env) -> bool {
    if gateway != own_url(env) {
        return false;
    }
    // Without a config there, the defaults have no keys.
    let Ok(found) = files::in_home(files::CONFIG_FILE, env).and_then(files::Found::at) else {
        return false;
    };
    found.config.routes.route(route).is_some_and(|route| {
        let mut upstreams = route.upstreams().iter();
        upstreams.all(|upstream| upstream.provider_key != ProviderKey::ForwardCaller)
    })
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
    let roots = own_cas(env);
    let answer = fetch::block_on(async { Fetcher::new(&roots, proxy)?.fetch(request).await })?;
    answer.map_err(|why| {
        if !why.ends_with("UnknownIssuer") {
            return why;
        }
        let [node, others] = CA_FILES;
        format!(
            "its certificate comes from a CA that isn't known here. If that's your company's, \
             name its file in ${node} and ${others}, where other programs look too"
        )
    })
}

/// The certificates in the files that [`CA_FILES`] name. What can't be read is
/// left out, as those programs do.
fn own_cas(env: &impl Env) -> Vec<CertificateDer<'static>> {
    let paths = CA_FILES.iter().filter_map(|name| env.var(name));
    paths
        .filter_map(|path| CertificateDer::pem_file_iter(path).ok())
        .flatten()
        .flatten()
        .filter(|ca| RootCertStore::empty().add(ca.clone()).is_ok())
        .collect()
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
