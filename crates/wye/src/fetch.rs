//! Small requests of Wye's own: to a gateway, to what `wye check` checks, and
//! to the identity providers that publish their keys.

use std::{error::Error, sync::Arc, time::Duration};

use bytes::Bytes;
use http::{HeaderValue, Method, Response, Uri, header::CONTENT_LENGTH, request};
use http_body_util::{BodyExt, Empty, LengthLimitError, Limited};
use hyper_rustls::HttpsConnector;
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use rustls::pki_types::CertificateDer;

use crate::proxy::{Proxy, ViaProxy};

/// Each request, the connection included, must finish within this.
const TIMEOUT: Duration = Duration::from_secs(5);

/// The longest answer that is read. Those that count here have a few KB.
const MAX_ANSWER_BYTES: usize = 1024 * 1024;

/// An HTTP and HTTPS client for requests without a body, built once for any
/// number of them.
pub(crate) struct Fetcher {
    client: Client<HttpsConnector<ViaProxy<HttpConnector>>, Empty<Bytes>>,
    proxy: Option<Arc<Proxy>>,
}

impl Fetcher {
    /// One that trusts the built-in web PKI roots and `roots`, and goes
    /// through `proxy` where it leads.
    pub(crate) fn new(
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
    pub(crate) fn proxy_to(&self, uri: &Uri) -> Option<&Proxy> {
        self.proxy.as_deref().filter(|proxy| proxy.leads_to(uri))
    }

    /// The answer to `request`, read to its end within [`TIMEOUT`]; else why
    /// there is none. A redirect is an answer too.
    pub(crate) async fn fetch(&self, request: request::Builder) -> Result<Response<Bytes>, String> {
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
            let body = Limited::new(body, MAX_ANSWER_BYTES).collect().await;
            let body = body.map_err(|e| {
                if e.is::<LengthLimitError>() {
                    "the answer is over 1 MiB".to_owned()
                } else {
                    crate::error_chain(&*e)
                }
            })?;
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

/// Runs `requests` to their end on this thread, which must not be a
/// runtime's.
pub(crate) fn block_on<T>(requests: impl Future<Output = T>) -> Result<T, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let result = runtime.block_on(requests);
    // Dropping it would wait for a name lookup that hangs.
    runtime.shutdown_background();
    Ok(result)
}
