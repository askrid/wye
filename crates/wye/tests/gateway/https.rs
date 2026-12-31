//! HTTPS, with a certificate of the gateway's own.

use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use rustls::{ClientConfig, RootCertStore, pki_types::CertificateDer};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};
use tokio_rustls::{TlsConnector, client::TlsStream};
use wye_testkit::TempDir;

use super::{
    cli::{Running, Setup, err, listens_on, out, wye},
    harness::*,
};

/// A folder with a certificate and its key, and the CA that callers know.
struct Certificate {
    ca: TestCa,
    dir: TempDir,
}

impl Certificate {
    fn new() -> Self {
        let (ca, dir) = (TestCa::generate(), TempDir::new("https"));
        let certificate = Self { ca, dir };
        certificate.renew();
        certificate
    }

    /// Puts another certificate, and its key, in the place of the last.
    fn renew(&self) {
        let (cert, key) = self.ca.issue(2020..4000);
        std::fs::write(self.dir.join("cert.pem"), cert).unwrap();
        std::fs::write(self.dir.join("key.pem"), key).unwrap();
    }

    /// The config of a gateway with it, in front of the provider at `addr`.
    fn config(&self, addr: SocketAddr) -> String {
        let dir = self.dir.display();
        config(
            &format!("cert_file = \"{dir}/cert.pem\"\nkey_file = \"{dir}/key.pem\""),
            &provider_at(addr),
        )
    }

    /// A gateway with it, in front of a provider with `handler`, changed by
    /// `adjust`.
    async fn gateway(&self, handler: Handler, adjust: impl FnOnce(Gateway) -> Gateway) -> Harness {
        let (addr, hits) = spawn_counted(handler).await;
        let config = self.config(addr);
        Harness::launch_adjusted(&config, resources(&config), hits, adjust).await
    }

    fn client_config(&self) -> ClientConfig {
        let mut roots = RootCertStore::empty();
        roots.add(self.ca.ca_cert()).unwrap();
        ClientConfig::builder_with_provider(Arc::new(wye_testkit::crypto_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth()
    }

    /// A client that would like HTTP/2, as many do.
    fn client(&self) -> Client<HttpsConnector<HttpConnector>, Full<Bytes>> {
        let connector = HttpsConnectorBuilder::new()
            .with_tls_config(self.client_config())
            .https_only()
            .enable_all_versions()
            .build();
        Client::builder(TokioExecutor::new()).build(connector)
    }

    /// An encrypted connection to `gateway`.
    async fn connect(&self, gateway: SocketAddr) -> TlsStream<TcpStream> {
        let stream = TcpStream::connect(gateway).await.unwrap();
        TlsConnector::from(Arc::new(self.client_config()))
            .connect("127.0.0.1".try_into().unwrap(), stream)
            .await
            .unwrap()
    }
}

/// An entry for the provider at `addr`, on this machine and so without a key.
fn provider_at(addr: SocketAddr) -> String {
    format!("[[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://{addr}\"\n")
}

/// What `config` names, read as `wye serve` reads it.
fn resources(config: &str) -> Resources {
    let config = Config::from_toml_str(config).unwrap();
    Resources::resolve(&config, Path::new("/"), None, None).unwrap()
}

/// The certificate that the gateway showed on `stream`.
fn shown(stream: &TlsStream<TcpStream>) -> CertificateDer<'static> {
    let (_, session) = stream.get_ref();
    session.peer_certificates().unwrap()[0].clone().into_owned()
}

/// The status line of the answer to a small request over `stream`, which stays
/// open.
async fn status(stream: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> String {
    let request = b"POST /v1/messages HTTP/1.1\r\nhost: localhost\r\ncontent-length: 2\r\n\r\n{}";
    stream.write_all(request).await.unwrap();
    let mut answer = BufReader::new(stream).lines();
    let line = tokio::time::timeout(WAIT, answer.next_line()).await;
    line.unwrap().unwrap().unwrap()
}

#[tokio::test]
async fn other_machines_need_https() {
    let certificate = Certificate::new();
    let distant = Gateway::with_distant_clients;
    let h = certificate.gateway(ok(), distant).await;
    let why = r#""this gateway has a certificate, so its address begins with https://""#;
    for (method, path, begins) in [
        ("POST", "/v1/messages", r#"{"type":"error","error":{"#),
        ("POST", "/v1/responses", r#"{"error":{"#),
        ("GET", "/healthz", r#"{"type":"error","error":{"#),
        ("GET", "/unknown", r#"{"type":"error","error":{"#),
    ] {
        let req = Request::builder().method(method).uri(path);
        let res = h.send(req, "").await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{path}");
        let body = String::from_utf8(read_body(res).await.to_vec()).unwrap();
        assert!(body.starts_with(begins) && body.contains(why), "{body}");
    }
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 0);

    let client = certificate.client();
    for (req, body) in [
        (messages().uri("/v1/messages"), "{}"),
        (Request::get("/healthz"), ""),
    ] {
        let path = req.uri_ref().unwrap().to_string();
        let req = req.uri(format!("https://{}{path}", h.gateway));
        let res = client.request(req.body(body.into()).unwrap()).await;
        let res = res.unwrap();
        assert_eq!(
            (res.status(), res.version()),
            (StatusCode::OK, Version::HTTP_11)
        );
        assert_eq!(read_body(res).await, body);
    }
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 1);
}

/// `wye run`, `wye status` and the health check of a container do.
#[tokio::test]
async fn programs_on_the_same_machine_may_use_either() {
    let certificate = Certificate::new();
    let h = certificate.gateway(ok(), |gateway| gateway).await;
    h.send_ok("{}").await;
    let mut encrypted = certificate.connect(h.gateway).await;
    assert_eq!(status(&mut encrypted).await, "HTTP/1.1 200 OK");
}

#[tokio::test]
async fn an_answer_streams_over_https() {
    let certificate = Certificate::new();
    let (tx, rx) = mpsc::channel(1);
    let handler = once(rx, async |rx| sse(channel(rx)));
    let h = certificate.gateway(handler, |gateway| gateway).await;
    let req = messages().uri(format!("https://{}/v1/messages", h.gateway));
    let answer = certificate.client().request(req.body("{}".into()).unwrap());
    let mut answer = tokio::time::timeout(WAIT, answer).await.unwrap().unwrap();
    for event in ["data: 1\n\n", "data: 2\n\n"] {
        tx.send(event.into()).await.unwrap();
        let frame = next_frame(answer.body_mut()).await;
        assert_eq!(frame.into_data().unwrap(), event);
    }
    drop(tx);
    assert_eq!(read_body(answer).await, "");
    assert_eq!(h.usage_record().await["outcome"], "completed");
}

/// The client reads its answer after an upload that the gateway refused, and
/// can tell from its end that nothing is missing.
#[tokio::test]
async fn a_refused_upload_ends_properly_over_https() {
    let certificate = Certificate::new();
    let h = certificate.gateway(ok(), |gateway| gateway).await;
    let mut client = certificate.connect(h.gateway).await;
    let upload = vec![b'x'; 4 << 20];
    let head = format!(
        "POST /v1/messages HTTP/1.1\r\nhost: localhost\r\ncontent-length: {}\r\n\r\n",
        upload.len()
    );
    client.write_all(head.as_bytes()).await.unwrap();
    for part in upload.chunks(1 << 20) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        client.write_all(part).await.unwrap();
    }
    let mut answer = String::new();
    let end = client.read_to_string(&mut answer);
    tokio::time::timeout(WAIT, end).await.unwrap().unwrap();
    assert!(answer.starts_with("HTTP/1.1 413 "), "{answer}");
}

/// `wye run` and `wye status` find a company's own CA where the programs do,
/// also among certificates that nobody can read.
#[tokio::test]
async fn a_gateway_may_have_a_certificate_of_the_companys_ca() {
    let certificate = Certificate::new();
    let h = certificate.gateway(ok(), |gateway| gateway).await;
    let dir = certificate.dir.display().to_string();
    let (all, ca) = (format!("{dir}/all.pem"), certificate.ca.ca_pem());
    let broken = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
    std::fs::write(&all, format!("{broken}{ca}")).unwrap();
    let unknown = "its certificate comes from a CA that isn't known here. If that's your \
                   company's, name its file in $NODE_EXTRA_CA_CERTS and $SSL_CERT_FILE, where \
                   other programs look too";
    for (args, name, file, code, says) in [
        (&["status"][..], "NODE_EXTRA_CA_CERTS", &all, 0, "answers."),
        (&["status"], "SSL_CERT_FILE", &all, 0, "answers."),
        (&["status"], "SSL_CERT_FILE", &dir, 3, unknown),
        (&["run", "echo", "ran"], "SSL_CERT_FILE", &all, 0, "ran"),
        (&["run", "echo", "ran"], "UNUSED", &all, 1, unknown),
    ] {
        let setup = Setup::new();
        let mut command = setup.wye(args);
        command.env("WYE_URL", format!("https://{}", h.gateway));
        command.env(name, file);
        // Off the runtime, which also serves the gateway.
        let output = tokio::task::spawn_blocking(move || command.output().unwrap());
        let output = output.await.unwrap();
        let said = format!("{}{}", out(&output), err(&output));
        assert_eq!(output.status.code(), Some(code), "{name}: {said}");
        assert!(said.contains(says), "{name}: {said}");
    }
}

/// Neither ends a connection that is open, and what a change says holds for
/// its next request.
#[tokio::test]
async fn a_change_reaches_the_connections_that_are_open() {
    let certificate = Certificate::new();
    let (addr, hits) = spawn_counted(ok()).await;
    let without = config("", &provider_at(addr));
    let distant = Gateway::with_distant_clients;
    let h = Harness::launch_adjusted(&without, resources(&without), hits, distant).await;
    let mut plain = TcpStream::connect(h.gateway).await.unwrap();
    assert_eq!(status(&mut plain).await, "HTTP/1.1 200 OK");

    let with = certificate.config(addr);
    h.change(&with, resources(&with));
    assert_eq!(status(&mut plain).await, "HTTP/1.1 400 Bad Request");
    let mut first = certificate.connect(h.gateway).await;
    assert_eq!(status(&mut first).await, "HTTP/1.1 200 OK");

    certificate.renew();
    h.change(&with, resources(&with));
    let renewed = certificate.connect(h.gateway).await;
    assert_ne!(shown(&renewed), shown(&first));

    h.change(&without, resources(&without));
    assert_eq!(status(&mut first).await, "HTTP/1.1 200 OK");
}

/// certbot and the like write new files in the place of the old ones, and
/// nobody restarts the gateway for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_renewed_certificate_applies_within_seconds() {
    let certificate = Certificate::new();
    let nowhere = certificate.config("127.0.0.1:1".parse().unwrap());
    let dir = &certificate.dir;
    std::fs::write(dir.join("wye.toml"), nowhere).unwrap();
    let mut serve = wye();
    serve.arg("serve").env("WYE_HOME", &**dir);
    let mut running = Running::spawn(serve);
    let mut said = running.stderr_lines();
    let mut line = || {
        let line = tokio::task::block_in_place(|| said.next().unwrap());
        line.replace(&format!("{}/", dir.display()), "")
    };
    let open_key = "wye: warning: server.key_file key.pem is open to group or others";
    assert!(line().starts_with(open_key));
    let listening = line();
    assert!(
        listening.starts_with("wye: listening on https://"),
        "{listening}"
    );
    let address = listens_on(&listening);
    let first = shown(&certificate.connect(address).await);

    certificate.renew();
    assert!(line().starts_with(open_key));
    assert_eq!(
        line(),
        "wye: the change to key.pem and cert.pem applies from now on"
    );
    assert_ne!(shown(&certificate.connect(address).await), first);
}
