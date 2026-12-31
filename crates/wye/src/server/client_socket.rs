//! A client's connection: one whose writes stop making progress is closed, and
//! a client that is still uploading gets to read its answer.
//!
//! A client that stops reading (a laptop lid closed mid-stream, a stuck
//! consumer) leaves its response unpolled, so no body-level timer runs; its
//! stream and upstream buffers would be held until TCP gives up, or forever
//! if the peer keeps acknowledging with a zero window. Downstream connections
//! are HTTP/1.1, one response at a time, so a blocked socket write is exactly
//! a stalled response.
//!
//! An answer that comes before the end of the upload, such as a refusal, ends
//! the connection: hyper reads no further and drops it. Dropped with unread
//! bytes, the kernel resets it, and most clients then report a network error
//! instead of the answer. So the rest of the upload is read and thrown away
//! first.

use std::{
    io,
    mem::MaybeUninit,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, ready},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    time::Instant,
};

use crate::idle::IdleTimer;

/// How long the rest of an upload is read after its answer, unless the client
/// closes first. It holds one of the gateway's connections for that long.
const LINGER: Duration = Duration::from_secs(30);

/// How long such an upload may pause. A client that has sent everything, and
/// keeps its side open, looks the same.
const LINGER_PAUSE: Duration = Duration::from_secs(2);

/// `io` whose writes fail with `TimedOut` once none has made progress for
/// `timeout`, and which reads the rest of an upload before it closes.
pub(super) struct ClientSocket<T> {
    io: T,
    /// Runs while a write is blocked, then while an upload pauses.
    idle: IdleTimer,
    /// Whether the last thing done was a write. A connection that waits for
    /// its next request was read from since.
    answered: bool,
    /// Whether the server is closing the connections that wait for a request.
    stopping: Arc<AtomicBool>,
    /// Until when the rest of an upload is read, once the answer has ended.
    linger: Option<Instant>,
}

impl<T> ClientSocket<T> {
    pub(super) fn new(io: T, timeout: Duration, stopping: Arc<AtomicBool>) -> Self {
        Self {
            io,
            idle: IdleTimer::new(timeout),
            answered: false,
            stopping,
            linger: None,
        }
    }

    /// Tracks the outcome of a write: progress restarts the timer; a blocked
    /// write fails once the stall has lasted the timeout.
    fn observe<R>(
        &mut self,
        cx: &mut Context<'_>,
        poll: Poll<io::Result<R>>,
    ) -> Poll<io::Result<R>> {
        if poll.is_ready() {
            self.idle.progressed();
            return poll;
        }
        ready!(self.idle.poll_expired(cx));
        Poll::Ready(Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "client accepted no response bytes within the client write timeout",
        )))
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for ClientSocket<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.answered = false;
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<T: AsyncRead + AsyncWrite + Unpin> AsyncWrite for ClientSocket<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.answered = true;
        let poll = Pin::new(&mut self.io).poll_write(cx, buf);
        self.observe(cx, poll)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.answered = true;
        let poll = Pin::new(&mut self.io).poll_write_vectored(cx, bufs);
        self.observe(cx, poll)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let poll = Pin::new(&mut self.io).poll_flush(cx);
        self.observe(cx, poll)
    }

    /// hyper drops the connection once this is done.
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let end = match this.linger {
            Some(end) => end,
            None => {
                // An encrypted connection has something to write first.
                let closed = Pin::new(&mut this.io).poll_shutdown(cx);
                ready!(this.observe(cx, closed))?;
                // No upload: many clients notice the close only at their next
                // request, and stopping would wait for each of them.
                if this.stopping.load(Ordering::Relaxed) && !this.answered {
                    return Poll::Ready(Ok(()));
                }
                this.idle = IdleTimer::new(LINGER_PAUSE);
                *this.linger.insert(Instant::now() + LINGER)
            }
        };
        let mut rest = [MaybeUninit::uninit(); 8 * 1024];
        while Instant::now() < end {
            let mut rest = ReadBuf::uninit(&mut rest);
            match Pin::new(&mut this.io).poll_read(cx, &mut rest) {
                Poll::Ready(Ok(())) if !rest.filled().is_empty() => this.idle.progressed(),
                Poll::Pending => {
                    ready!(this.idle.poll_expired(cx));
                    break;
                }
                // The client has closed.
                Poll::Ready(_) => break,
            }
        }
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt, BufWriter, DuplexStream, duplex},
        time::{sleep, timeout},
    };

    use super::*;

    fn socket<T>(io: T) -> ClientSocket<T> {
        ClientSocket::new(io, Duration::from_secs(60), Arc::default())
    }

    #[tokio::test(start_paused = true)]
    async fn a_write_blocked_past_the_timeout_fails() {
        let (client, mut server) = duplex(64);
        let mut io = socket(client);
        io.write_all(&[0; 64]).await.unwrap();
        // The pipe is full and nobody reads: the next write blocks, then fails.
        let err = io.write_all(&[0; 1]).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        let mut buf = [0; 64];
        server.read_exact(&mut buf).await.unwrap();
    }

    /// What waits to be written then is the end of an encrypted connection.
    #[tokio::test(start_paused = true)]
    async fn a_close_blocked_past_the_timeout_fails() {
        let (server, _client) = duplex(64);
        let mut io = socket(BufWriter::new(server));
        io.write_all(&[0; 65]).await.unwrap();
        let started = Instant::now();
        let closed = timeout(Duration::from_secs(600), io.shutdown()).await;
        assert_eq!(closed.unwrap().unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.elapsed().as_secs(), 60);
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_reader_that_keeps_reading_is_not_cut_off() {
        let (client, mut server) = duplex(64);
        let mut io = socket(client);
        let reader = tokio::spawn(async move {
            let mut buf = [0; 64];
            for _ in 0..10 {
                // Each read comes 50 s after the last: never 60 s without progress.
                sleep(Duration::from_secs(50)).await;
                server.read_exact(&mut buf).await.unwrap();
            }
        });
        for _ in 0..10 {
            io.write_all(&[0; 64]).await.unwrap();
        }
        reader.await.unwrap();
    }

    /// Answers as hyper does, which looks once more for the rest of the
    /// upload, and shuts down; the seconds that took.
    async fn refuse(mut io: ClientSocket<DuplexStream>) -> u64 {
        io.write_all(b"refused").await.unwrap();
        let _ = timeout(Duration::ZERO, io.read_u8()).await;
        let started = Instant::now();
        io.shutdown().await.unwrap();
        started.elapsed().as_secs()
    }

    #[tokio::test(start_paused = true)]
    async fn the_rest_of_an_upload_is_read_before_closing() {
        let (server, mut client) = duplex(64);
        let client = tokio::spawn(async move {
            // A slow uplink: a pause, then more than the pipe holds.
            for _ in 0..10 {
                sleep(Duration::from_secs(1)).await;
                client.write_all(&[0; 200]).await.unwrap();
            }
            let mut answer = String::new();
            client.read_to_string(&mut answer).await.unwrap();
            answer
        });
        assert_eq!(refuse(socket(server)).await, 10, "closed with the client");
        assert_eq!(client.await.unwrap(), "refused");
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_never_closes_is_not_waited_for_longer() {
        let (server, _client) = duplex(64);
        assert_eq!(refuse(socket(server)).await, LINGER_PAUSE.as_secs());

        let (server, mut client) = duplex(64);
        let client = tokio::spawn(async move {
            while client.write_all(&[0; 64]).await.is_ok() {
                sleep(Duration::from_millis(10)).await;
            }
        });
        assert_eq!(refuse(socket(server)).await, LINGER.as_secs());
        client.await.unwrap();
    }

    /// It would hold up every shutdown of the gateway.
    #[tokio::test(start_paused = true)]
    async fn an_idle_connection_closes_at_once_when_the_gateway_stops() {
        let (server, _client) = duplex(64);
        let io = socket(server);
        io.stopping.store(true, Ordering::Relaxed);
        assert_eq!(refuse(io).await, 0);
    }
}
