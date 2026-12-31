//! A gateway behind a company proxy, which is the only way to the provider.

use std::process::Command;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::TcpStream,
};
use wye::Proxy;
use wye_testkit::TempDir;

use super::{
    cli::{Running, err, out, post, wye},
    harness::*,
};

/// A proxy that answers each `CONNECT` with `answer`, and leads to `provider`
/// after a 200; and what it was asked.
async fn proxy(
    answer: &'static str,
    provider: SocketAddr,
) -> (SocketAddr, mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (asked, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let asked = asked.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    assert!(client.read_buf(&mut head).await.unwrap() > 0);
                }
                let _ = asked.send(String::from_utf8(head).unwrap());
                let answer = format!("HTTP/1.1 {answer}\r\n\r\n");
                client.write_all(answer.as_bytes()).await.unwrap();
                if answer.contains(" 200 ") {
                    let mut provider = TcpStream::connect(provider).await.unwrap();
                    let _ = copy_bidirectional(&mut client, &mut provider).await;
                }
            });
        }
    });
    (addr, rx)
}

/// A provider over TLS, and what `pick` makes of each request to it.
async fn provider<T: Send + 'static>(
    ca: &TestCa,
    pick: fn(Seen) -> T,
) -> (SocketAddr, mpsc::Receiver<T>) {
    let (handler, seen) = recording(pick);
    (
        spawn_upstream(handler, Arc::default(), Some(ca), None).await,
        seen,
    )
}

/// The `[[upstreams]]` entry for the provider that only a proxy leads to.
fn entry(lines: &str) -> String {
    let name = TestCa::NAME;
    format!("[[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://{name}\"\n{lines}\n")
}

/// A gateway that trusts `ca`, and goes through the proxy at `url` to every
/// host but those in `direct`.
async fn gateway(url: &str, direct: &str, ca: &TestCa, telemetry: &str) -> Harness {
    let proxy = Proxy::from_env(|name| match name {
        "HTTPS_PROXY" => Some(url.to_owned()),
        "NO_PROXY" => Some(direct.to_owned()),
        _ => None,
    });
    let resources = Resources {
        proxy: proxy.unwrap(),
        ..with_upstreams(vec![trusting(ca, PROVIDER_KEY)])
    };
    let entry = entry("provider_key = { env = \"UNUSED\" }");
    let config = config("", &format!("{entry}{telemetry}"));
    Harness::launch_config(&config, resources, Arc::default()).await
}

#[tokio::test]
async fn a_proxy_learns_only_where_the_request_goes() {
    let ca = TestCa::generate();
    let (addr, mut seen) = provider(&ca, |seen| (seen.version, seen.headers)).await;
    let (proxy, mut asked) = proxy("200 Connection established", addr).await;
    let h = gateway(&format!("http://me:pa%3Ass@{proxy}"), "", &ca, "").await;
    for _ in 0..2 {
        h.send_ok("{}").await;
        let (version, headers) = seen.recv().await.unwrap();
        assert_eq!(version, Version::HTTP_2);
        assert_eq!(headers["x-api-key"], PROVIDER_KEY);
        assert!(headers.get("proxy-authorization").is_none());
    }
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(
        asked.recv().await.unwrap(),
        format!(
            "CONNECT provider.invalid:443 HTTP/1.1\r\nHost: provider.invalid:443\r\n\
             User-Agent: wye/{version}\r\nProxy-Authorization: Basic bWU6cGE6c3M=\r\n\r\n"
        )
    );
    assert!(asked.try_recv().is_err(), "both took one connection");
}

#[tokio::test]
async fn telemetry_goes_through_it_too() {
    let ca = TestCa::generate();
    let (addr, _seen) = provider(&ca, |_| ()).await;
    let (proxy, mut asked) = proxy("200 OK", addr).await;
    let telemetry = "[telemetry]\notlp_endpoint = \"https://provider.invalid:4318\"";
    let h = gateway(&format!("http://{proxy}"), "", &ca, telemetry).await;
    h.send_ok("{}").await;
    for port in [443, 4318] {
        let head = tokio::time::timeout(WAIT, asked.recv()).await.unwrap();
        let expected = format!("CONNECT provider.invalid:{port} HTTP/1.1\r\n");
        assert!(head.unwrap().starts_with(&expected), "{expected}");
    }
}

#[tokio::test]
async fn without_a_tunnel_the_request_fails() {
    let ca = TestCa::generate();
    let nobody = "127.0.0.1:9".parse().unwrap();
    let (refusing, mut asked) = proxy("403 Forbidden", nobody).await;
    let refusing = format!("http://{refusing}");
    for (url, direct, expected) in [
        (&*refusing, "", "connect_proxy"),
        // Nothing listens on this port.
        ("http://127.0.0.1:9", "", "connect_proxy"),
        // The proxy isn't asked for a host that it doesn't lead to.
        (&refusing, "a.example, invalid", "connect_dns"),
    ] {
        let h = gateway(url, direct, &ca, "").await;
        let res = h.send(messages(), "{}").await;
        assert_eq!(res.status(), StatusCode::BAD_GATEWAY);
        read_body(res).await;
        let record = h.usage_record().await;
        assert_eq!(record["upstream_error"], expected, "{url} {direct}");
    }
    assert!(asked.recv().await.is_some());
    assert!(asked.try_recv().is_err());
}

/// `wye serve` and `wye check` find it in their environment.
#[tokio::test]
async fn the_environment_names_the_proxy() {
    let ca = TestCa::generate();
    let (addr, _seen) = provider(&ca, |_| ()).await;
    let (leading, _asked) = proxy("200 OK", addr).await;
    let (refusing, _asked) = proxy("403 Blocked", addr).await;
    let home = TempDir::new("behind-a-proxy");
    std::fs::write(home.join("ca.pem"), ca.ca_pem()).unwrap();
    let entry = entry("provider_key = \"caller\"\nca_file = \"ca.pem\"");
    let text = format!("[server]\nlisten = \"127.0.0.1:0\"\n{entry}");
    std::fs::write(home.join("wye.toml"), text).unwrap();
    let wye = |command: &str, proxy: &str| -> Command {
        let mut wye = wye();
        wye.arg(command).env("WYE_HOME", &*home);
        wye.env("https_proxy", proxy);
        wye
    };
    let socks = "socks5://me:secret@127.0.0.1:1080";
    let (leading, refusing) = (format!("http://{leading}"), format!("http://{refusing}"));
    let commands = [
        wye("serve", &leading),
        wye("check", &leading),
        wye("check", &refusing),
        wye("check", socks),
        wye("serve", socks),
    ];
    // Off the runtime, which also serves the proxies.
    let (message, answer, outputs) = tokio::task::spawn_blocking(move || {
        let [serve, rest @ ..] = commands;
        let mut running = Running::spawn(serve);
        let (message, addr) = running.listening();
        let answer = std::io::read_to_string(post(addr)).unwrap();
        (message, answer, rest.map(|mut wye| wye.output().unwrap()))
    })
    .await
    .unwrap();
    assert!(
        message.ends_with(&format!("/usage.jsonl, proxy {leading})")),
        "{message}"
    );
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
    let provider = "upstream anthropic: https://provider.invalid/v1/messages";
    for (output, code, expected) in [
        (&outputs[0], 0, format!("ok    {provider} reachable in ")),
        (
            &outputs[0],
            0,
            format!(" ms through {leading} (answered 200; "),
        ),
        (
            &outputs[1],
            1,
            format!("FAIL  {provider} unreachable: the proxy {refusing} answered 403 Forbidden\n"),
        ),
        (
            &outputs[2],
            1,
            "FAIL  $HTTPS_PROXY begins with socks5://".into(),
        ),
        (
            &outputs[3],
            1,
            "wye: $HTTPS_PROXY begins with socks5://".into(),
        ),
    ] {
        let said = format!("{}{}", out(output), err(output));
        assert_eq!(output.status.code(), Some(code), "{said}");
        assert!(said.contains(&expected), "{expected}---\n{said}");
        assert!(!said.contains("secret"), "{said}");
    }
}
