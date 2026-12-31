//! The address where Prometheus reads the metrics (`prometheus_listen`).
//!
//! It isn't a path of the gateway's own address, because a caller's token
//! would open everyone's totals there, and Prometheus would need one too.

use std::{convert::Infallible, net::SocketAddr, sync::Arc, time::Duration};

use bytes::Bytes;
use gateway_core::config::CLIENT_WRITE_TIMEOUT;
use http::{HeaderValue, Method, Request, Response, StatusCode, header::CONTENT_TYPE};
use http_body_util::Full;
use hyper::{server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
};

use super::{MAX_CONNECTION_BUFFER, accept_until, client_socket::ClientSocket, pause_after};
use crate::usage_log::Metrics;

/// The path that Prometheus asks unless it's told another.
const PATH: &str = "/metrics";

/// The most connections at once. Each is for one answer.
const MAX_CONNECTIONS: usize = 16;

/// How long a connection may take to ask.
const ASK_TIMEOUT: Duration = Duration::from_secs(10);

/// Where the metrics are, with `listener` at `address`.
pub(crate) fn metrics_url(address: SocketAddr) -> String {
    format!("http://{address}{PATH}")
}

/// Answers at `listener` until dropped.
pub(super) async fn serve(listener: TcpListener, metrics: Arc<Metrics>) -> Infallible {
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new());
    http.header_read_timeout(ASK_TIMEOUT);
    http.max_buf_size(MAX_CONNECTION_BUFFER);
    // An idle connection would keep one of the few places.
    http.keep_alive(false);
    let mut connections = JoinSet::new();
    let accept = |connections: &mut JoinSet<_>,
                  accepted: std::io::Result<(TcpStream, SocketAddr)>| {
        let (stream, _) = match accepted {
            Ok(accepted) => accepted,
            Err(e) => return pause_after(&e),
        };
        let socket = ClientSocket::new(stream, CLIENT_WRITE_TIMEOUT, Arc::default());
        let metrics = Arc::clone(&metrics);
        let service = service_fn(move |req| {
            let answer = answer(&req, &metrics);
            async move { Ok::<_, Infallible>(answer) }
        });
        connections.spawn(http.serve_connection(TokioIo::new(socket), service));
        false
    };
    let never = std::future::pending();
    accept_until(&listener, MAX_CONNECTIONS, &mut connections, &accept, never).await
}

/// The metrics at [`PATH`], and nothing else.
fn answer<B>(req: &Request<B>, metrics: &Metrics) -> Response<Full<Bytes>> {
    let read = matches!(*req.method(), Method::GET | Method::HEAD);
    let (status, text) = if read && req.uri().path() == PATH {
        (StatusCode::OK, metrics.prometheus())
    } else {
        (
            StatusCode::NOT_FOUND,
            format!("the metrics are at {PATH}\n"),
        )
    };
    let mut answer = Response::new(Full::from(text));
    *answer.status_mut() = status;
    let kind = HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8");
    answer.headers_mut().insert(CONTENT_TYPE, kind);
    answer
}
