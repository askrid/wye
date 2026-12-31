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
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
};

use crate::{
    Gateway,
    auth::ConnectionAuth,
    usage_log::{UsageLog, UsageOut},
};

mod client_socket;

use client_socket::ClientSocket;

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

/// Serves connections until `shutdown` resolves, then shuts down in two phases.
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
/// Returns whether the usage log was written out soon after that. If not,
/// `usage_out` is not draining (a log reader that stopped): a write to it may
/// block a thread for good, so the caller should not wait on one.
pub async fn serve(
    listener: TcpListener,
    gateway: Arc<Gateway>,
    shutdown: impl Future<Output = ()>,
    stop_now: impl Future<Output = ()>,
    usage_out: UsageOut<impl AsyncWrite + Send + Unpin + 'static>,
) -> bool {
    let (log, writer) = UsageLog::start(usage_out, gateway.sinks());
    // Aborted on return, and if `serve` itself is dropped.
    let mut background = JoinSet::new();
    background.spawn(gateway.watch_for_sleep());
    let graceful = GracefulShutdown::new();
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new());
    http.header_read_timeout(CLIENT_IDLE_TIMEOUT);
    http.max_buf_size(MAX_CONNECTION_BUFFER);
    // Owns every connection task; aborted after the grace period.
    let mut connections = JoinSet::new();
    // One permit per open connection, released when its task ends.
    let slots = Arc::new(Semaphore::new(gateway.max_connections));
    // Set once the connections that wait for a request are being closed.
    let stopping = Arc::new(AtomicBool::new(false));
    // `connections` is an argument, not a capture, so `accept_until` can also
    // reap from it. Returns whether to pause.
    let accept = |connections: &mut JoinSet<_>,
                  slot: OwnedSemaphorePermit,
                  accepted: std::io::Result<(TcpStream, SocketAddr)>| {
        // Accept errors (file descriptor exhaustion, say) are transient: they
        // must not stop the server.
        let (stream, _) = match accepted {
            Ok(accepted) => accepted,
            Err(e) => return pause_after(&e),
        };
        let _ = stream.set_nodelay(true);
        // Best effort: without it the kernel autotunes.
        let _ = socket2::SockRef::from(&stream).set_send_buffer_size(CLIENT_SEND_BUFFER);
        let io = TokioIo::new(ClientSocket::new(
            stream,
            gateway.client_write_timeout,
            Arc::clone(&stopping),
        ));
        let gateway = Arc::clone(&gateway);
        let log = log.clone();
        // One per connection, dropped with it; see `auth`.
        let auth = Arc::new(ConnectionAuth::default());
        let service = service_fn(move |req| {
            let gateway = Arc::clone(&gateway);
            let log = log.clone();
            let auth = Arc::clone(&auth);
            async move { Ok::<_, Infallible>(gateway.handle(req, &log, &auth).await) }
        });
        // Watched by `graceful` so shutdown can ask it to finish its current request.
        let connection = graceful.watch(http.serve_connection(io, service));
        connections.spawn(async move {
            let served = connection.await;
            drop(slot);
            served
        });
        false
    };

    accept_until(&listener, &slots, &mut connections, &accept, shutdown).await;
    gateway.start_draining();
    tokio::pin!(stop_now);
    let drain = tokio::time::timeout(gateway.drain_delay, &mut stop_now);
    let drained = accept_until(&listener, &slots, &mut connections, &accept, drain).await;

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
    background.shutdown().await;
    // The writer ends once the last handle is gone: here and in drained connections.
    drop(log);
    tokio::time::timeout(LOG_FLUSH_TIMEOUT, writer)
        .await
        .is_ok()
}

/// Serves `listener` with `accept` until `stop` resolves, whose output it
/// returns, reaping finished connections so the set stays as large as the
/// live ones. A connection is accepted only with one of `slots`, which its
/// task holds.
async fn accept_until<T: 'static, S>(
    listener: &TcpListener,
    slots: &Arc<Semaphore>,
    connections: &mut JoinSet<T>,
    accept: &impl Fn(
        &mut JoinSet<T>,
        OwnedSemaphorePermit,
        std::io::Result<(TcpStream, SocketAddr)>,
    ) -> bool,
    stop: impl Future<Output = S>,
) -> S {
    tokio::pin!(stop);
    // Cancel safety: a slot dropped before its accept returns is released,
    // and `acquire_owned`, `accept`, and `join_next` lose nothing when
    // another branch wins; a pause delays the other branches by at most
    // ACCEPT_ERROR_PAUSE.
    loop {
        tokio::select! {
            accepted = async {
                // The semaphore is never closed, so this waits for a slot.
                let slot = Arc::clone(slots).acquire_owned().await;
                (slot, listener.accept().await)
            } => {
                let (Ok(slot), accepted) = accepted else { return stop.await };
                if accept(connections, slot, accepted) {
                    tokio::time::sleep(ACCEPT_ERROR_PAUSE).await;
                }
            },
            Some(_) = connections.join_next() => {}
            stopped = &mut stop => return stopped,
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
