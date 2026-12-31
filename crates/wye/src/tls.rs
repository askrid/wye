//! The TLS client every outbound connection uses: upstreams, the OTLP
//! exporter, `wye check`, and the question whether a gateway answers.
//! Built-in web PKI roots plus the configured extra roots, ring as the
//! crypto provider. The gateway's own HTTPS shares that
//! ([`crate::startup::https`]).

use std::sync::Arc;

use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::connect::HttpConnector;
use rustls::{ClientConfig, RootCertStore, pki_types::CertificateDer};

use crate::{
    StartupError,
    proxy::{Proxy, ViaProxy},
};

/// An HTTP/1.1 client connector for `http` and `https` URLs, trusting
/// `extra_roots` besides the built-in roots, and going through `proxy` where
/// it leads.
pub(crate) fn https_connector(
    extra_roots: &[CertificateDer<'static>],
    proxy: Option<Arc<Proxy>>,
) -> Result<HttpsConnector<ViaProxy<HttpConnector>>, StartupError> {
    let mut http = HttpConnector::new();
    http.enforce_http(false);
    Ok(HttpsConnectorBuilder::new()
        .with_tls_config(client_config(extra_roots)?)
        .https_or_http()
        .enable_http1()
        .wrap_connector(ViaProxy::new(http, proxy)))
}

/// Built-in web PKI roots plus the configured extra roots.
pub(crate) fn roots(
    extra_roots: &[CertificateDer<'static>],
) -> Result<RootCertStore, StartupError> {
    let mut roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    for cert in extra_roots {
        roots
            .add(cert.clone())
            .map_err(|e| StartupError::Tls(format!("invalid CA certificate: {e}")))?;
    }
    Ok(roots)
}

/// A client that trusts [`roots`].
pub(crate) fn client_config(
    extra_roots: &[CertificateDer<'static>],
) -> Result<ClientConfig, StartupError> {
    Ok(
        ClientConfig::builder_with_provider(Arc::new(crypto_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| StartupError::Tls(e.to_string()))?
            .with_root_certificates(roots(extra_roots)?)
            .with_no_client_auth(),
    )
}

/// rustls's ring crypto provider, which every TLS connection Wye makes
/// uses.
#[expect(
    deprecated,
    reason = "rustls 0.23.48 deprecates its ring provider for lacking post-quantum key exchange; Wye keeps ring, the measured crypto with no C build, until a benchmarked move to aws-lc-rs"
)]
pub(crate) fn crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}
