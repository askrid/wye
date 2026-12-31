//! The mock upstream: what it receives, and the answers tests give it.

use super::*;

/// Upstream response body that yields chunks as the test sends them.
pub(crate) struct ChannelBody(pub(crate) mpsc::Receiver<Bytes>);

impl Body for ChannelBody {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.0
            .poll_recv(cx)
            .map(|chunk| chunk.map(|b| Ok(Frame::data(b))))
    }
}

/// The body of a mock upstream's response: whole, or sent by the test.
pub(crate) type UpBody = Either<Full<Bytes>, ChannelBody>;

/// A request as the mock upstream received it, its body read whole.
pub(crate) struct Seen {
    pub(crate) version: Version,
    pub(crate) method: Method,
    pub(crate) uri: Uri,
    pub(crate) headers: HeaderMap,
    pub(crate) body: Bytes,
}

/// How a mock upstream answers each request it receives.
pub(crate) type Handler =
    Arc<dyn Fn(Seen) -> Pin<Box<dyn Future<Output = Response<UpBody>> + Send>> + Send + Sync>;

/// A plain-HTTP mock upstream, and the count of requests it receives.
pub(crate) async fn spawn_counted(handler: Handler) -> (SocketAddr, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let upstream = spawn_upstream(handler, Arc::clone(&hits), None, None).await;
    (upstream, hits)
}

/// A mock upstream serving `handler`, over TLS with `tls`, counting its
/// requests in `hits`; `max_streams` limits its HTTP/2 streams per connection.
pub(crate) async fn spawn_upstream(
    handler: Handler,
    hits: Arc<AtomicUsize>,
    tls: Option<&TestCa>,
    max_streams: Option<u32>,
) -> SocketAddr {
    let serve = move |req: Request<Incoming>| {
        let handler = Arc::clone(&handler);
        hits.fetch_add(1, Ordering::Relaxed);
        async move {
            let (parts, body) = req.into_parts();
            // An aborted request body never reaches the handler.
            let Ok(body) = body.collect().await.map(|b| b.to_bytes()) else {
                return full(StatusCode::BAD_REQUEST, "incomplete request body");
            };
            handler(Seen {
                version: parts.version,
                method: parts.method,
                uri: parts.uri,
                headers: parts.headers,
                body,
            })
            .await
        }
    };
    wye_testkit::spawn_upstream(serve, tls, max_streams).await
}

/// A response of `status` with the whole `body`.
pub(crate) fn full(status: StatusCode, body: impl Into<Bytes>) -> Response<UpBody> {
    let mut res = Response::new(Either::Left(Full::new(body.into())));
    *res.status_mut() = status;
    res
}

/// `res` as an event stream.
pub(crate) fn sse(mut res: Response<UpBody>) -> Response<UpBody> {
    res.headers_mut()
        .insert("content-type", "text/event-stream".parse().unwrap());
    res
}

/// A response whose body is the chunks the test sends on `rx`'s channel.
pub(crate) fn channel(rx: mpsc::Receiver<Bytes>) -> Response<UpBody> {
    Response::new(Either::Right(ChannelBody(rx)))
}

/// A response that sends `first`, then nothing more until the gateway drops
/// it.
pub(crate) fn stalls_after(first: &'static [u8]) -> Response<UpBody> {
    let (tx, rx) = mpsc::channel(1);
    tx.try_send(Bytes::from_static(first)).unwrap();
    tokio::spawn(async move { tx.closed().await });
    channel(rx)
}

/// The senders of the responses a [`held_open`] upstream keeps open.
pub(crate) type Held = Arc<std::sync::Mutex<Vec<mpsc::Sender<Bytes>>>>;

/// An upstream whose responses are event streams that stay open, silent,
/// until their senders, kept in the returned list, drop.
pub(crate) fn held_open() -> (Handler, Held) {
    let held = Held::default();
    let open = Arc::clone(&held);
    let handler: Handler = Arc::new(move |_| {
        let (tx, rx) = mpsc::channel(1);
        open.lock().unwrap().push(tx);
        Box::pin(async move { sse(channel(rx)) })
    });
    (handler, held)
}

/// `res` as JSON.
pub(crate) fn json(mut res: Response<UpBody>) -> Response<UpBody> {
    res.headers_mut()
        .insert("content-type", "application/json".parse().unwrap());
    res
}

/// An upstream that answers every request with `reply()`.
pub(crate) fn answering(reply: impl Fn() -> Response<UpBody> + Send + Sync + 'static) -> Handler {
    let reply = Arc::new(reply);
    Arc::new(move |_| {
        let reply = Arc::clone(&reply);
        Box::pin(async move { reply() })
    })
}

/// An upstream that answers its one request with `respond(value)`; another
/// request is a panic the gateway sees as a broken connection.
pub(crate) fn once<T, Fut>(value: T, respond: impl Fn(T) -> Fut + Send + Sync + 'static) -> Handler
where
    T: Send + 'static,
    Fut: Future<Output = Response<UpBody>> + Send + 'static,
{
    let value = std::sync::Mutex::new(Some(value));
    Arc::new(move |_| {
        let value = value.lock().unwrap().take().unwrap();
        Box::pin(respond(value))
    })
}

/// An upstream that answers `200 {}`.
pub(crate) fn ok() -> Handler {
    answering(|| full(StatusCode::OK, "{}"))
}

/// An upstream that answers `200 {}` and passes `pick` of each request it
/// receives to the returned channel.
pub(crate) fn recording<T: Send + 'static>(pick: fn(Seen) -> T) -> (Handler, mpsc::Receiver<T>) {
    recording_reply(pick, || full(StatusCode::OK, "{}"))
}

/// [`recording`], answering `reply()`. A receiver the test dropped is
/// tolerated.
pub(crate) fn recording_reply<T: Send + 'static>(
    pick: fn(Seen) -> T,
    reply: impl Fn() -> Response<UpBody> + Send + Sync + 'static,
) -> (Handler, mpsc::Receiver<T>) {
    let (tx, rx) = mpsc::channel(8);
    let reply = Arc::new(reply);
    let handler: Handler = Arc::new(move |seen: Seen| {
        let tx = tx.clone();
        let reply = Arc::clone(&reply);
        Box::pin(async move {
            let _ = tx.send(pick(seen)).await;
            reply()
        })
    });
    (handler, rx)
}

/// An upstream that accepts connections and says nothing, so no TLS
/// handshake with it ever ends.
pub(crate) async fn silent() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            open.push(stream);
        }
    });
    addr
}

/// A TLS upstream speaking HTTP/2 through h2 that reads each connection's
/// first request whole, then resets its stream with `code`, keeping the
/// connection open.
pub(crate) async fn resetting_streams(ca: Arc<TestCa>, code: h2::Reason) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let ca = Arc::clone(&ca);
            tokio::spawn(async move {
                let tls = ca.accept(stream).await.unwrap();
                let mut connection = h2::server::handshake(tls).await.unwrap();
                if let Some(Ok((request, mut respond))) = connection.accept().await {
                    // The body is read in its own task while the loop below
                    // keeps polling the connection: h2 reads frames only
                    // while the connection is polled, so a DATA frame that
                    // arrives after the HEADERS would otherwise never come.
                    tokio::spawn(async move {
                        let mut body = request.into_body();
                        while let Some(Ok(chunk)) = body.data().await {
                            let _ = body.flow_control().release_capacity(chunk.len());
                        }
                        respond.send_reset(code);
                    });
                }
                while connection.accept().await.is_some() {}
            });
        }
    });
    addr
}

/// An HTTP/2 frame, read by hand, for what h2's server cannot do or show.
#[derive(Debug)]
pub(crate) struct H2Frame {
    pub(crate) kind: u8,
    pub(crate) flags: u8,
    pub(crate) stream: u32,
    pub(crate) payload: Vec<u8>,
}

impl H2Frame {
    const DATA: u8 = 0x0;
    pub(crate) const HEADERS: u8 = 0x1;
    pub(crate) const SETTINGS: u8 = 0x4;
    const GOAWAY: u8 = 0x7;
    pub(crate) const WINDOW_UPDATE: u8 = 0x8;
    const ACK: u8 = 0x1;
    const END_STREAM: u8 = 0x1;

    /// The next frame, `None` at the connection's end.
    async fn read(from: &mut (impl tokio::io::AsyncRead + Unpin)) -> Option<Self> {
        use tokio::io::AsyncReadExt;

        let mut head = [0u8; 9];
        from.read_exact(&mut head).await.ok()?;
        let [l0, l1, l2, kind, flags, s0, s1, s2, s3] = head;
        let mut payload = vec![0u8; u32::from_be_bytes([0, l0, l1, l2]) as usize];
        from.read_exact(&mut payload).await.ok()?;
        let stream = u32::from_be_bytes([s0, s1, s2, s3]);
        Some(Self {
            kind,
            flags,
            stream,
            payload,
        })
    }

    /// The bytes of a frame on the connection itself, stream 0.
    fn write(kind: u8, flags: u8, payload: &[u8]) -> Vec<u8> {
        let len = u32::try_from(payload.len()).unwrap().to_be_bytes();
        [&len[1..], &[kind, flags, 0, 0, 0, 0], payload].concat()
    }
}

/// The connection of a client to a TLS upstream that speaks HTTP/2 by hand,
/// after the client's preface.
async fn h2_by_hand(
    ca: &TestCa,
    stream: tokio::net::TcpStream,
) -> impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + use<> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut tls = ca.accept(stream).await.unwrap();
    let settings = H2Frame::write(H2Frame::SETTINGS, 0, &[]);
    tls.write_all(&settings).await.unwrap();
    let mut preface = [0u8; 24];
    tls.read_exact(&mut preface).await.unwrap();
    tls
}

/// A TLS upstream that passes on the HTTP/2 frames its first client sends
/// before a request, then drops the connection.
pub(crate) async fn first_frames(ca: Arc<TestCa>) -> (SocketAddr, JoinHandle<Vec<H2Frame>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let frames = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut tls = h2_by_hand(&ca, stream).await;
        let mut frames = Vec::new();
        while let Some(frame) = H2Frame::read(&mut tls).await {
            if frame.kind == H2Frame::HEADERS {
                break;
            }
            frames.push(frame);
        }
        frames
    });
    (addr, frames)
}

/// A TLS upstream speaking HTTP/2 by hand, because h2's server cannot send a
/// `GOAWAY` of its choosing: it reads each connection's first request whole,
/// then answers with a `GOAWAY` of `code` and `last_stream_id` and closes
/// the connection. A last stream id of 0 refuses the request (the first
/// stream, 1); 1 or more covers it, as a request the upstream may have
/// processed.
pub(crate) async fn goaway_after_request(
    ca: Arc<TestCa>,
    last_stream_id: u32,
    code: u32,
) -> SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let ca = Arc::clone(&ca);
            tokio::spawn(async move {
                let mut tls = h2_by_hand(&ca, stream).await;
                while let Some(frame) = H2Frame::read(&mut tls).await {
                    match (frame.kind, frame.flags) {
                        (H2Frame::SETTINGS, 0) => {
                            let ack = H2Frame::write(H2Frame::SETTINGS, H2Frame::ACK, &[]);
                            tls.write_all(&ack).await.unwrap();
                        }
                        (H2Frame::HEADERS | H2Frame::DATA, flags)
                            if flags & H2Frame::END_STREAM != 0 =>
                        {
                            let reason = [last_stream_id.to_be_bytes(), code.to_be_bytes()];
                            let goaway = H2Frame::write(H2Frame::GOAWAY, 0, &reason.concat());
                            tls.write_all(&goaway).await.unwrap();
                            // Closed with nothing unread, so the client gets
                            // the GOAWAY before the end, not a reset.
                            let _ = tls.shutdown().await;
                            let mut rest = Vec::new();
                            let _ = tls.read_to_end(&mut rest).await;
                            return;
                        }
                        _ => {}
                    }
                }
            });
        }
    });
    addr
}
