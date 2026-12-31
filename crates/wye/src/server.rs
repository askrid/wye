//! Listener, connection lifecycle, and graceful shutdown.

use std::{
    convert::Infallible,
    future::Future,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hyper::{server::conn::http1, service::service_fn};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    server::graceful::GracefulShutdown,
};
use tokio::{
    io::AsyncWrite,
    net::{TcpListener, TcpStream},
    sync::{Mutex, watch},
    task::JoinSet,
};
use tokio_util::either::Either;

use crate::{
    Gateway,
    usage_log::{UsageLog, UsageOut, write_losses},
};

mod client_socket;
mod https;
mod prometheus;

use client_socket::ClientSocket;
use https::ClientStream;
pub(crate) use https::same_machine;
pub(crate) use prometheus::metrics_url;

/// Upper bound on a client connection's read buffer (hyper's default is ~400 KiB).
///
/// hyper grows the buffer while a large request body arrives and keeps it for
/// the connection's lifetime. An agent resends its whole context (hundreds of
/// KB) and then holds the stream open for minutes, so the grown buffer
/// dominated per-stream memory: 150 KB of live heap per idle stream after a
/// 512 KB request on the TLS path, 49 KB with this cap, at no measurable
/// upload cost there. The cap also bounds request headers, so it stays well
/// above an 8 KiB gateway token plus Claude Code's headers.
const MAX_CONNECTION_BUFFER: usize = 32 * 1024;

/// Kernel send buffer of a client connection, macOS's initial size.
///
/// Left to autotuning, the kernel grows the send buffer of a connection whose
/// client has stopped reading to as much as 4 MiB, kernel memory that Wye's own
/// bounds do not see. Fixed, 256 stalled clients hold 32 MB of send buffers
/// (64 MB on Linux, which doubles the value it is given, for bookkeeping).
/// It limits one response to 128 KiB per round trip: far above token pace, and
/// clients usually sit behind a load balancer less than a millisecond away.
const CLIENT_SEND_BUFFER: usize = 128 * 1024;

/// How long a client connection may wait for the headers of a request, from
/// its start or since the last answer.
///
/// A load balancer keeps idle connections and sends the next request over
/// one, so it has to be the side that closes them. Closed here first, a
/// request already on its way is lost, and the balancer answers with a 502.
/// Google's keep theirs for 600 seconds, which can't be changed. AWS's do for
/// 60 unless set otherwise, and Caddy for 120.
/// What an idle connection costs is bounded by `max_connections`.
const CLIENT_IDLE_TIMEOUT: Duration = Duration::from_secs(620);

/// How long `serve` waits for the last usage records after connections close:
/// two seconds for a collector, and one to write the log.
const LOG_FLUSH_TIMEOUT: Duration = Duration::from_secs(3);

/// The pause after an accept error that is not one connection's (out of file
/// descriptors, say): the listener stays ready, so retrying at once spins a core.
const ACCEPT_ERROR_PAUSE: Duration = Duration::from_millis(100);

/// What answers a request: a config's gateway, and the usage log with that
/// config's prices and exports.
struct Serving {
    gateway: Arc<Gateway>,
    log: UsageLog,
}

/// Serves connections until `shutdown` resolves, then shuts down in two phases.
///
/// `gateways` holds the gateway that answers. When another one takes its
/// place, that one gets each request that comes from then on, also over the
/// connections that are open. The old one finishes what it has begun. A new
/// connection may be HTTPS if the gateway has a certificate then.
///
/// At most the gateway's `max_connections` are open at once: at the limit,
/// accepting stops until one closes, and new connections wait in the
/// kernel's listen queue, whose own limit refuses the rest. Closing them
/// instead would answer each with work and invite an immediate retry.
///
/// The phases:
///
/// 1. Draining, for the gateway's drain delay: `/readyz` fails, but new
///    connections and requests are still served, so load balancers stop
///    routing here before connections are refused.
/// 2. Grace: the listener closes and active requests get the shutdown grace
///    period to finish; the rest are cancelled.
///
/// Both end early when `stop_now` resolves, which is polled only then.
///
/// Prometheus can read the metrics at `metrics_listener`, if there is one,
/// until the end of all that.
///
/// Returns whether the usage log was written out soon after that. If not,
/// `usage_out` is not draining (a log reader that stopped): a write to it may
/// block a thread for good, so the caller should not wait on one.
pub async fn serve(
    listener: TcpListener,
    metrics_listener: Option<TcpListener>,
    mut gateways: watch::Receiver<Arc<Gateway>>,
    shutdown: impl Future<Output = ()>,
    stop_now: impl Future<Output = ()>,
    usage_out: UsageOut<impl AsyncWrite + Send + Unpin + 'static>,
) -> bool {
    let usage_out = Arc::new(Mutex::new(usage_out));
    // What runs beside the requests of each gateway, until the last of them
    // is written down.
    let mut writers = JoinSet::new();
    let mut start = |gateway: Arc<Gateway>| {
        let (log, writer) = UsageLog::new(Arc::clone(&usage_out), gateway.sinks());
        let watch = gateway.watch_for_sleep();
        while writers.try_join_next().is_some() {}
        writers.spawn(async {
            tokio::select! {
                () = writer => {}
                never = watch => match never {},
            }
        });
        Arc::new(Serving { gateway, log })
    };
    let first = Arc::clone(&gateways.borrow_and_update());
    // Every later gateway goes on with them (`Gateway::after`).
    let metrics = Arc::clone(&first.metrics);
    let mut for_prometheus = JoinSet::new();
    if let Some(listener) = metrics_listener {
        for_prometheus.spawn(prometheus::serve(listener, Arc::clone(&metrics)));
    }
    let (current, serving) = watch::channel(start(first));
    let graceful = GracefulShutdown::new();
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new());
    http.header_read_timeout(CLIENT_IDLE_TIMEOUT);
    http.max_buf_size(MAX_CONNECTION_BUFFER);
    // Owns every connection task; aborted after the grace period.
    let mut connections = JoinSet::new();
    // Set once the connections that wait for a request are being closed.
    let stopping = Arc::new(AtomicBool::new(false));
    // `connections` is an argument, not a capture, so `accept_until` can also
    // reap from it. Returns whether to pause.
    let accept = |connections: &mut JoinSet<_>,
                  accepted: std::io::Result<(TcpStream, SocketAddr)>| {
        // Accept errors (file descriptor exhaustion, say) are transient: they
        // must not stop the server.
        let (stream, peer) = match accepted {
            Ok(accepted) => accepted,
            Err(e) => return pause_after(&e),
        };
        let _ = stream.set_nodelay(true);
        // Best effort: without it the kernel autotunes.
        let _ = socket2::SockRef::from(&stream).set_send_buffer_size(CLIENT_SEND_BUFFER);
        let gateway = Arc::clone(&serving.borrow().gateway);
        let here = stream.local_addr();
        let near = here.is_ok_and(|here| (gateway.same_machine)(peer.ip(), here.ip()));
        let (http, serving, stopping) = (http.clone(), serving.clone(), Arc::clone(&stopping));
        let timeout = gateway.client_write_timeout;
        let connection = move |stream: ClientStream| {
            let exposed = !near && matches!(stream, Either::Left(_));
            let io = TokioIo::new(ClientSocket::new(stream, timeout, stopping));
            let service = service_fn(move |req| {
                let now = Arc::clone(&serving.borrow());
                async move { Ok::<_, Infallible>(now.gateway.handle(req, &now.log, exposed).await) }
            });
            http.serve_connection(io, service)
        };
        // Watched by `graceful` so shutdown can ask it to finish its current request.
        let watcher = graceful.watcher();
        match gateway.https.clone() {
            None => connections.spawn(watcher.watch(connection(Either::Left(stream)))),
            Some(https) => connections.spawn(async move {
                match https::open(stream, https).await {
                    Ok(stream) => watcher.watch(connection(stream)).await,
                    // The client knows more about it: it gets an alert that
                    // says what went wrong, or gave up by itself.
                    Err(_) => Ok(()),
                }
            }),
        };
        false
    };

    tokio::pin!(shutdown);
    let gateway = loop {
        let gateway = Arc::clone(&serving.borrow().gateway);
        let next = async {
            tokio::select! {
                () = &mut shutdown => None,
                Ok(()) = gateways.changed() => Some(Arc::clone(&gateways.borrow_and_update())),
            }
        };
        let most = gateway.max_connections;
        match accept_until(&listener, most, &mut connections, &accept, next).await {
            Some(next) => current.send_replace(start(next)),
            None => break gateway,
        };
    };
    gateway.start_draining();
    tokio::pin!(stop_now);
    let drain = tokio::time::timeout(gateway.drain_delay, &mut stop_now);
    let most = gateway.max_connections;
    let drained = accept_until(&listener, most, &mut connections, &accept, drain).await;

    drop(listener);
    stopping.store(true, Ordering::Relaxed);
    // Unless it was to stop while it drained.
    if drained.is_err() {
        let grace = tokio::time::timeout(gateway.shutdown_grace, graceful.shutdown());
        tokio::select! {
            _ = grace => {}
            () = stop_now => {}
        }
    }
    // Past the grace period: cancel what is left. Dropping a connection drops
    // its response bodies, which closes their upstream requests.
    connections.shutdown().await;
    // The writers end once the last handle is gone: here and in drained connections.
    drop((current, serving));
    let written = async {
        while writers.join_next().await.is_some() {}
        write_losses(&usage_out, &metrics).await;
    };
    tokio::time::timeout(LOG_FLUSH_TIMEOUT, written)
        .await
        .is_ok()
}

/// Serves `listener` with `accept` until `stop` resolves, whose output it
/// returns. It reaps finished connections, so that the set is as large as the
/// live ones, and accepts none while there are `most` of them.
async fn accept_until<T: 'static, S>(
    listener: &TcpListener,
    most: usize,
    connections: &mut JoinSet<T>,
    accept: &impl Fn(&mut JoinSet<T>, std::io::Result<(TcpStream, SocketAddr)>) -> bool,
    stop: impl Future<Output = S>,
) -> S {
    tokio::pin!(stop);
    // Cancel safety: `accept` and `join_next` lose nothing when another branch
    // wins; a pause delays the other branches by at most ACCEPT_ERROR_PAUSE.
    loop {
        tokio::select! {
            // In this order, so that a connection meets what came before it.
            biased;
            stopped = &mut stop => return stopped,
            Some(_) = connections.join_next() => {}
            accepted = listener.accept(), if connections.len() < most => {
                if accept(connections, accepted) {
                    tokio::time::sleep(ACCEPT_ERROR_PAUSE).await;
                }
            },
        }
    }
}

/// Whether an accept error calls for a pause: not when one connection failed
/// before it was accepted (reset, aborted), which the next accept moves past.
fn pause_after(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{ConnectionAborted, ConnectionReset, Interrupted, WouldBlock};
    !matches!(
        error.kind(),
        ConnectionAborted | ConnectionReset | Interrupted | WouldBlock
    )
}

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};

    use super::pause_after;

    #[test]
    fn pauses_on_resource_errors_only() {
        // EMFILE: the process is out of file descriptors.
        assert!(pause_after(&Error::from_raw_os_error(24)));
        assert!(!pause_after(&Error::from(ErrorKind::ConnectionAborted)));
        assert!(!pause_after(&Error::from(ErrorKind::ConnectionReset)));
    }
}
