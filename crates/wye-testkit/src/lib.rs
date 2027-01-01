//! Test and benchmark support shared by `wye`'s tests and `wye-bench`.
//!
//! - [`TestCa`]: a throwaway CA and a server certificate for `127.0.0.1` and
//!   one name.
//! - [`jwt`]: identity-provider signing keys, JWKS documents, tokens, and an
//!   identity provider that publishes its keys.
//! - [`spawn_upstream`]: a mock upstream over plain HTTP/1.1, or over TLS with
//!   HTTP/2 or HTTP/1.1 negotiated by ALPN, like a real provider.
//! - [`serve`]: a server for tests that have no runtime.
//! - [`TempDir`]: a fresh directory, removed on drop.
//!
//! Not for production use: keys are generated per process (the RSA ones are
//! fixed files) and never protected.
// Test support: setup failures abort the test or benchmark that called them.
#![allow(clippy::expect_used)]

pub mod jwt;

use std::{
    convert::Infallible,
    error::Error,
    future::Future,
    io::{BufRead, BufReader, Read, Write},
    net::SocketAddr,
    ops::{Deref, Range},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use bytes::Bytes;
use http::{Request, Response};
use hyper::{
    body::{Body, Incoming},
    service::service_fn,
};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto,
};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DnType, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, date_time_ymd,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

/// A CA and a server certificate it signed for `127.0.0.1` and [`Self::NAME`].
pub struct TestCa {
    issuer: Issuer<'static, KeyPair>,
    ca_cert: CertificateDer<'static>,
    ca_pem: String,
    acceptor: TlsAcceptor,
}

impl TestCa {
    /// A name that resolves nowhere (RFC 6761), so only a proxy leads to it.
    pub const NAME: &str = "provider.invalid";

    /// A fresh CA and server certificate, whose server negotiates HTTP/2 or
    /// HTTP/1.1 by ALPN.
    pub fn generate() -> Self {
        let ca_key = KeyPair::generate().expect("CA key");
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("CA params");
        // Distinct subject names: rcgen's default is the same for every certificate,
        // and OpenSSL treats a leaf whose subject equals its issuer as self-signed.
        ca_params
            .distinguished_name
            .push(DnType::CommonName, "wye test CA");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        // Python 3.13+ (strict X.509 verification) rejects CAs without key usage.
        ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let ca = ca_params.self_signed(&ca_key).expect("CA certificate");
        let issuer = Issuer::new(ca_params, ca_key);
        let (server, server_key) = server_certificate(&issuer, 1975..4096);

        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(crypto_provider()))
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![server.der().clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(server_key.serialize_der())),
            )
            .expect("server TLS config");
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];

        Self {
            issuer,
            ca_cert: ca.der().clone(),
            ca_pem: ca.pem(),
            acceptor: TlsAcceptor::from(Arc::new(config)),
        }
    }

    /// Another server certificate for the same names, valid from New Year of
    /// one of `years` to that of the other, and its private key, both PEM.
    pub fn issue(&self, years: Range<i32>) -> (String, String) {
        let (certificate, key) = server_certificate(&self.issuer, years);
        (certificate.pem(), key.serialize_pem())
    }

    /// The CA certificate, for a client root store.
    pub fn ca_cert(&self) -> CertificateDer<'static> {
        self.ca_cert.clone()
    }

    /// The CA certificate as PEM, for an upstream's `ca_file`.
    pub fn ca_pem(&self) -> &str {
        &self.ca_pem
    }

    /// `stream` after the server's TLS handshake, which offers HTTP/2 and
    /// HTTP/1.1 by ALPN: for a test's own server, speaking a protocol by
    /// hand.
    pub async fn accept(
        &self,
        stream: TcpStream,
    ) -> std::io::Result<tokio_rustls::server::TlsStream<TcpStream>> {
        self.acceptor.accept(stream).await
    }
}

fn server_certificate(issuer: &Issuer<'_, KeyPair>, years: Range<i32>) -> (Certificate, KeyPair) {
    let key = KeyPair::generate().expect("server key");
    let mut params = CertificateParams::new(["127.0.0.1", TestCa::NAME].map(str::to_owned))
        .expect("server params");
    params.not_before = date_time_ymd(years.start, 1, 1);
    params.not_after = date_time_ymd(years.end, 1, 1);
    params
        .distinguished_name
        .push(DnType::CommonName, "127.0.0.1");
    // Python 3.13+ (strict X.509 verification) rejects leaf certificates
    // without an Authority Key Identifier.
    params.use_authority_key_identifier_extension = true;
    let certificate = params.signed_by(&key, issuer).expect("server certificate");
    (certificate, key)
}

/// Serves `handler` on `127.0.0.1` until the runtime stops; returns the address.
///
/// With `tls`, connections use TLS and negotiate HTTP/2 or HTTP/1.1 by ALPN;
/// without it, plain HTTP/1.1 (or HTTP/2 with prior knowledge).
/// `max_streams` sets the HTTP/2 concurrent stream limit per connection (hyper's default: 200).
pub async fn spawn_upstream<F, Fut, B>(
    handler: F,
    tls: Option<&TestCa>,
    max_streams: Option<u32>,
) -> SocketAddr
where
    F: Fn(Request<Incoming>) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Response<B>> + Send + 'static,
    B: Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Box<dyn Error + Send + Sync>>,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let acceptor = tls.map(|ca| ca.acceptor.clone());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                // Out of file descriptors, most likely: retrying at once would
                // spin a core, which in the benchmark mock reads as gateway
                // latency.
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                continue;
            };
            let _ = stream.set_nodelay(true);
            let handler = handler.clone();
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let service = service_fn(move |req| {
                    let response = handler(req);
                    async move { Ok::<_, Infallible>(response.await) }
                });
                let mut builder = auto::Builder::new(TokioExecutor::new());
                if let Some(max) = max_streams {
                    builder.http2().max_concurrent_streams(max);
                }
                // Connection errors (client went away, failed handshake) end only that connection.
                let _ = match acceptor {
                    Some(acceptor) => match acceptor.accept(stream).await {
                        Ok(tls) => builder.serve_connection(TokioIo::new(tls), service).await,
                        Err(_) => return,
                    },
                    None => {
                        builder
                            .serve_connection(TokioIo::new(stream), service)
                            .await
                    }
                };
            });
        }
    });
    addr
}

/// A server on this machine for tests that have no runtime, over plain
/// HTTP/1.1; returns its address. `answer` gets each request as it came and
/// says the status and the body of the answer. It runs on a thread of its own
/// until the process ends.
pub fn serve(mut answer: impl FnMut(&str) -> (u16, String) + Send + 'static) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    let address = listener.local_addr().expect("its address");
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            // A client that left early gets no answer.
            let _ = reply(&stream, &mut answer);
        }
    });
    format!("http://{address}")
}

fn reply(
    mut stream: &std::net::TcpStream,
    answer: &mut impl FnMut(&str) -> (u16, String),
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    while !request.ends_with("\r\n\r\n") {
        if reader.read_line(&mut request)? == 0 {
            return Ok(());
        }
    }
    let length = request.lines().find_map(|line| {
        let (name, value) = line.split_once(": ")?;
        let length = name.eq_ignore_ascii_case("content-length");
        length.then(|| value.parse().ok())?
    });
    let length = length.unwrap_or_default();
    reader.take(length).read_to_string(&mut request)?;
    let (status, body) = answer(&request);
    write!(
        stream,
        "HTTP/1.1 {status} \r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// A fresh directory under the system's, removed on drop, so tests running in
/// parallel never share one and a failing test leaves nothing behind.
pub struct TempDir(PathBuf);

impl TempDir {
    /// `name` only helps to tell directories apart when debugging.
    pub fn new(name: &str) -> Self {
        static CREATED: AtomicUsize = AtomicUsize::new(0);
        let n = CREATED.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("wye-{name}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).expect("temporary directory");
        Self(path)
    }
}

impl Deref for TempDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// rustls's ring crypto provider, the one the gateway uses, for the test
/// and benchmark TLS peers.
#[expect(
    deprecated,
    reason = "rustls 0.23.48 deprecates its ring provider for lacking post-quantum key exchange; Wye keeps ring, the measured crypto with no C build, until a benchmarked move to aws-lc-rs"
)]
pub fn crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}
