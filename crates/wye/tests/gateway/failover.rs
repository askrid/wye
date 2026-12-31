//! Failover within a route of two or more upstreams: rejections that prove a
//! request was not processed move it to the next upstream, with the same
//! bytes; nothing else does.

use gateway_core::route::FAILOVER_MAX_BODY_BYTES;

use super::harness::*;

/// An upstream that records the bodies it receives and answers `status`,
/// counted in `hits`.
async fn counted(
    status: StatusCode,
    hits: &Arc<AtomicUsize>,
) -> (SocketAddr, mpsc::Receiver<Bytes>) {
    let (handler, rx) = recording_reply(|seen| seen.body, move || full(status, "{}"));
    (
        spawn_upstream(handler, Arc::clone(hits), None, None).await,
        rx,
    )
}

/// [`counted`], for a test that does not count.
async fn upstream(status: StatusCode) -> (SocketAddr, mpsc::Receiver<Bytes>) {
    counted(status, &Arc::default()).await
}

/// An upstream that rejects every request at once, without reading its body.
async fn rejecting(tls: Option<&TestCa>) -> SocketAddr {
    let reject = |_req: Request<Incoming>| async {
        let mut res = Response::new(Full::new(Bytes::from_static(
            br#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
        )));
        *res.status_mut() = StatusCode::TOO_MANY_REQUESTS;
        res
    };
    wye_testkit::spawn_upstream(reject, tls, None).await
}

/// An upstream that reads a request to its end and closes without an answer:
/// the provider may be processing it, so a resend could bill it twice.
async fn losing() -> SocketAddr {
    use tokio::io::AsyncReadExt;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut request = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = socket.read(&mut buf).await {
            request.extend_from_slice(&buf[..n]);
            if request.ends_with(BODY.as_bytes()) {
                break;
            }
        }
    });
    addr
}

/// The lines of an upstream of `provider`, whose API is at `addr`.
fn lines(provider: &str, addr: SocketAddr) -> String {
    let path = if provider == "vertex" {
        VERTEX_LOCATION
    } else {
        ""
    };
    format!("provider = \"{provider}\"\nbase_url = \"http://{addr}{path}\"")
}

/// [`lines`] of Anthropic's.
fn anthropic(addr: SocketAddr) -> String {
    lines("anthropic", addr)
}

/// The config of two upstreams tried in order, each given as its own
/// lines: the second a standby.
fn two_upstreams(max_body: usize, a: &str, b: &str) -> String {
    format!(
        "[server]\nlisten = \"127.0.0.1:0\"\nmax_request_body_bytes = {max_body}\n\
         [[upstreams]]\nid = \"a\"\n{a}\nprovider_key = {{ env = \"UNUSED\" }}\n\
         [[upstreams]]\nid = \"b\"\nstandby = true\n{b}\nprovider_key = {{ env = \"UNUSED\" }}\n"
    )
}

fn key(name: &str) -> UpstreamResources {
    UpstreamResources::new(UpstreamAuth::api_key(name).unwrap())
}

async fn launch(config: &str, a: UpstreamResources) -> Harness {
    let resources = with_upstreams(vec![a, key("key-b")]);
    Harness::launch_config(config, resources, Arc::default()).await
}

/// Two plain upstreams.
async fn gateway(a: SocketAddr, b: SocketAddr) -> Harness {
    let config = two_upstreams(1024, &anthropic(a), &anthropic(b));
    launch(&config, key("key-a")).await
}

/// Two plain upstreams, for bodies larger than failover keeps.
async fn large_bodies(a: SocketAddr, b: SocketAddr) -> Harness {
    let max_body = usize::try_from(FAILOVER_MAX_BODY_BYTES).unwrap() * 2;
    let config = two_upstreams(max_body, &anthropic(a), &anthropic(b));
    launch(&config, key("key-a")).await
}

/// A body one byte over [`FAILOVER_MAX_BODY_BYTES`].
fn too_large_to_keep() -> String {
    let start = r#"{"model":"claude-opus-5-5","max_tokens":1,"messages":[],"pad":""#;
    let end = r#""}"#;
    let pad = usize::try_from(FAILOVER_MAX_BODY_BYTES).unwrap() + 1 - start.len() - end.len();
    format!("{start}{}{end}", "x".repeat(pad))
}

const BODY: &str =
    r#"{"model":"claude-opus-5-5","max_tokens":1,"messages":[{"role":"user","content":"hello"}]}"#;

#[tokio::test]
async fn a_rate_limit_or_an_overload_moves_the_request_to_the_next_upstream() {
    for status in [429, 529] {
        let (a, mut seen_a) = upstream(StatusCode::from_u16(status).unwrap()).await;
        let (b, mut seen_b) = upstream(StatusCode::OK).await;
        let h = gateway(a, b).await;
        h.send_ok(BODY).await;
        assert_eq!(seen_a.recv().await.unwrap(), BODY);
        assert_eq!(seen_b.recv().await.unwrap(), BODY, "the same bytes, resent");
        let record = h.usage_record().await;
        assert_eq!(record["upstream"], "b");
        assert_eq!(
            record["failovers"],
            serde_json::json!([{"upstream": "a", "reason": status.to_string()}])
        );
    }
}

#[tokio::test]
async fn a_refused_connection_moves_the_request_on() {
    let (b, mut seen_b) = upstream(StatusCode::OK).await;
    // Nothing listens on port 1.
    let h = gateway("127.0.0.1:1".parse().unwrap(), b).await;
    h.send_ok(BODY).await;
    assert_eq!(seen_b.recv().await.unwrap(), BODY);
    let record = h.usage_record().await;
    assert_eq!(
        record["failovers"],
        serde_json::json!([{"upstream": "a", "reason": "connect"}])
    );
}

/// The connect timeout covers the TLS handshake, so a request whose
/// handshake stalls moves on as after a refused connection, and doesn't wait
/// out the response header timeout.
#[tokio::test]
async fn a_stalled_tls_handshake_moves_the_request_on() {
    let (b, mut seen_b) = upstream(StatusCode::OK).await;
    let config = two_upstreams(
        1024,
        &(over_tls(&anthropic(silent().await)) + "\nconnect_timeout = \"1s\""),
        &anthropic(b),
    );
    let h = launch(&config, key("key-a")).await;
    let res = tokio::time::timeout(WAIT, h.send(messages(), BODY))
        .await
        .expect("answered within the connect timeout, not the header timeout");
    assert_eq!(res.status(), StatusCode::OK);
    read_body(res).await;
    assert_eq!(seen_b.recv().await.unwrap(), BODY);
    let record = h.usage_record().await;
    assert_eq!(
        record["failovers"],
        serde_json::json!([{"upstream": "a", "reason": "connect"}])
    );
}

#[tokio::test]
async fn other_failures_and_large_bodies_are_answered_as_they_are() {
    // A 500 may already have been processed: never resent.
    let hits = Arc::new(AtomicUsize::new(0));
    let (a, _seen_a) = counted(StatusCode::INTERNAL_SERVER_ERROR, &hits).await;
    let (b, _seen_b) = counted(StatusCode::OK, &hits).await;
    let h = gateway(a, b).await;
    let res = h.send(messages(), BODY).await;
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    read_body(res).await;
    assert_eq!(hits.load(Ordering::Relaxed), 1);
    assert!(h.usage_record().await.get("failovers").is_none());

    // A body over FAILOVER_MAX_BODY_BYTES is not kept: the 429 stands.
    let hits = Arc::new(AtomicUsize::new(0));
    let (a, _seen_a) = counted(StatusCode::TOO_MANY_REQUESTS, &hits).await;
    let (b, _seen_b) = counted(StatusCode::OK, &hits).await;
    let h = large_bodies(a, b).await;
    let res = h.send(messages(), too_large_to_keep()).await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    read_body(res).await;
    assert_eq!(hits.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn failover_names_the_model_as_each_upstream_does() {
    let alias = "[[aliases]]\nname = \"coding\"\nmodel = \"claude-opus-5-5\"\n";
    let aliased = BODY.replace("claude-opus-5-5", "coding");
    let messages = "/v1/messages?beta=true".to_owned();
    let prefixed = |prefix: &str| {
        let body = BODY.replace("claude-", &format!("{prefix}claude-"));
        (messages.clone(), body)
    };
    let in_address = (
        format!("{VERTEX_LOCATION}/publishers/anthropic/models/claude-opus-5-5:rawPredict"),
        BODY.replace(
            r#""model":"claude-opus-5-5""#,
            r#""anthropic_version":"vertex-2023-10-16""#,
        ),
    );
    // The provider, its own setting, and the address and the body it gets.
    let anthropic = ("anthropic", "", prefixed(""));
    let bedrock = ("bedrock", "", prefixed("anthropic."));
    let other = (
        "anthropic",
        "model_prefix = \"anthropic/\"",
        prefixed("anthropic/"),
    );
    let vertex = ("vertex", "", in_address);
    let recorder = |status| {
        let what = |seen: Seen| {
            let body = String::from_utf8(seen.body.to_vec()).unwrap();
            (seen.uri.to_string(), body)
        };
        recording_reply(what, move || full(status, "{}"))
    };
    for (first, second) in [
        (&anthropic, &bedrock),
        (&bedrock, &anthropic),
        (&bedrock, &other),
        (&anthropic, &vertex),
        (&vertex, &anthropic),
        (&vertex, &bedrock),
    ] {
        let (handler_a, mut seen_a) = recorder(StatusCode::TOO_MANY_REQUESTS);
        let (handler_b, mut seen_b) = recorder(StatusCode::OK);
        let a = spawn_upstream(handler_a, Arc::default(), None, None).await;
        let b = spawn_upstream(handler_b, Arc::default(), None, None).await;
        let entry = |(provider, extra, _): &(&str, &str, _), addr| {
            format!("{}\n{extra}", lines(provider, addr))
        };
        let config = two_upstreams(1024, &entry(first, a), &entry(second, b));
        let h = launch(&format!("{config}\n{alias}"), key("key-a")).await;
        for sent in [BODY.to_owned(), aliased.clone()] {
            h.send_ok(sent).await;
            assert_eq!(seen_a.recv().await.unwrap(), first.2);
            assert_eq!(seen_b.recv().await.unwrap(), second.2);
            assert_eq!(h.usage_record().await["upstream"], "b");
        }
    }
}

/// Past its bound a body stops being kept, which only shows once it has
/// started: a body without a declared length.
#[tokio::test]
async fn a_chunked_body_too_large_to_keep_answers_the_rejection() {
    use tokio::io::AsyncReadExt;

    let hits = Arc::new(AtomicUsize::new(0));
    let (a, _seen_a) = counted(StatusCode::TOO_MANY_REQUESTS, &hits).await;
    let (b, _seen_b) = counted(StatusCode::OK, &hits).await;
    let h = large_bodies(a, b).await;
    let body = too_large_to_keep();
    let request = format!(
        "POST /v1/messages HTTP/1.1\r\nhost: localhost\r\ntransfer-encoding: chunked\r\n\
         connection: close\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
        body.len()
    );
    let mut client = h.raw(request.as_bytes()).await;
    let mut answer = Vec::new();
    client.read_to_end(&mut answer).await.unwrap();
    let answer = String::from_utf8_lossy(&answer);
    assert!(answer.starts_with("HTTP/1.1 429"), "{answer}");
    assert_eq!(hits.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_rejection_during_the_upload_resends_the_whole_body() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let a = rejecting(None).await;
    let (b, mut seen_b) = upstream(StatusCode::OK).await;
    let h = gateway(a, b).await;

    // The rejection arrives while the client is still uploading: hyper drops
    // the attempt's body, which hands back the bytes sent and the unread
    // rest, so the next upstream gets the whole body as the client finishes.
    let body = format!(
        r#"{{"model":"claude-opus-5-5","messages":[],"pad":"{}"}}"#,
        "x".repeat(900)
    );
    let (start, rest) = body.split_at(40);
    let head = format!(
        "POST /v1/messages HTTP/1.1\r\nhost: localhost\r\ncontent-type: application/json\r\n\
         anthropic-version: 2023-06-01\r\ncontent-length: {}\r\n\r\n{start}",
        body.len()
    );
    let mut client = h.raw(head.as_bytes()).await;
    // Time for the rejection to arrive first. Nothing signals it: a hit on
    // the rejecting upstream proves only that the head arrived. The test
    // passes either way, but exercises the hand-back only when the 429 wins.
    tokio::time::sleep(Duration::from_millis(200)).await;
    client.write_all(rest.as_bytes()).await.unwrap();
    let mut head = [0u8; 12];
    tokio::time::timeout(WAIT, client.read_exact(&mut head))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&head, b"HTTP/1.1 200");
    assert_eq!(seen_b.recv().await.unwrap(), body.as_str());
    assert_eq!(
        h.usage_record().await["failovers"],
        serde_json::json!([{"upstream": "a", "reason": "429"}])
    );
}

#[tokio::test]
async fn an_upload_cut_off_by_the_upstream_moves_on() {
    use tokio::io::AsyncReadExt;

    // Reads the request head and a little of the body, then resets the
    // connection, like a provider that rejects early and closes: the body
    // was not delivered whole, so the request cannot have been processed.
    let cutting = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cut_addr = cutting.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = cutting.accept().await else {
                return;
            };
            let mut buf = vec![0u8; 16 * 1024];
            let _ = socket.read(&mut buf).await;
            // Closing with unread data resets the connection.
            drop(socket);
        }
    });
    let (b, mut seen_b) = upstream(StatusCode::OK).await;
    let config = two_upstreams(8 << 20, &anthropic(cut_addr), &anthropic(b));
    let h = launch(&config, key("key-a")).await;
    let body = format!(
        r#"{{"model":"claude-opus-5-5","pad":"{}"}}"#,
        "x".repeat(4 << 20)
    );
    h.send_ok(body.clone()).await;
    assert_eq!(seen_b.recv().await.unwrap(), body, "the whole body, resent");
    assert_eq!(
        h.usage_record().await["failovers"],
        serde_json::json!([{"upstream": "a", "reason": "connect"}])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn early_rejections_over_http2_move_concurrent_uploads_on() {
    // The production shape: TLS and HTTP/2 to the provider, which rejects
    // each upload before reading it.
    let ca = TestCa::generate();
    let a = rejecting(Some(&ca)).await;
    let (b, mut seen_b) = upstream(StatusCode::OK).await;
    let config = two_upstreams(4 << 20, &over_tls(&anthropic(a)), &anthropic(b));
    let h = Arc::new(launch(&config, trusting(&ca, "key-a")).await);
    let body = format!(
        r#"{{"model":"claude-opus-5-5","pad":"{}"}}"#,
        "x".repeat(1 << 20)
    );
    // The recording upstream holds 8 bodies: read them as they arrive.
    let received = tokio::spawn(async move {
        let mut bodies = Vec::new();
        while bodies.len() < 32 {
            bodies.push(seen_b.recv().await.unwrap());
        }
        bodies
    });
    let mut uploads = tokio::task::JoinSet::new();
    for _ in 0..32 {
        let h = Arc::clone(&h);
        let body = body.clone();
        uploads.spawn(async move {
            let res = h.send(messages(), body.clone()).await;
            let status = res.status();
            read_body(res).await;
            status
        });
    }
    while let Some(status) = uploads.join_next().await {
        assert_eq!(status.unwrap(), StatusCode::OK);
    }
    let bodies = tokio::time::timeout(WAIT, received).await.unwrap().unwrap();
    assert!(bodies.iter().all(|b| *b == body), "every body resent whole");
}

#[tokio::test]
async fn a_connection_lost_after_the_whole_body_is_not_failed_over() {
    let hits = Arc::new(AtomicUsize::new(0));
    let (b, _seen_b) = counted(StatusCode::OK, &hits).await;
    let h = gateway(losing().await, b).await;
    let res = h.send(messages(), BODY).await;
    assert_eq!(res.status(), StatusCode::BAD_GATEWAY);
    read_body(res).await;
    // A failover would have waited for b's answer, so b's hit would have
    // come before the 502.
    assert_eq!(
        hits.load(Ordering::Relaxed),
        0,
        "the request was sent twice"
    );
    let record = h.usage_record().await;
    assert!(record.get("failovers").is_none());
    assert_eq!(record["outcome"], "upstream_error");
    assert_eq!(record["upstream_error"], "closed");
}

/// The same after a failover: the third of three upstreams gets nothing.
#[tokio::test]
async fn a_resent_body_lost_after_the_whole_is_not_sent_again() {
    let (a, _seen_a) = upstream(StatusCode::TOO_MANY_REQUESTS).await;
    let hits = Arc::new(AtomicUsize::new(0));
    let (c, _seen_c) = counted(StatusCode::OK, &hits).await;
    let config = format!(
        "{}[[upstreams]]\nid = \"c\"\nstandby = true\n{}\nprovider_key = {{ env = \"UNUSED\" }}\n",
        two_upstreams(1024, &anthropic(a), &anthropic(losing().await)),
        anthropic(c)
    );
    let resources = with_upstreams(vec![key("key-a"), key("key-b"), key("key-c")]);
    let h = Harness::launch_config(&config, resources, Arc::default()).await;
    let res = h.send(messages(), BODY).await;
    assert_eq!(res.status(), StatusCode::BAD_GATEWAY);
    read_body(res).await;
    assert_eq!(
        hits.load(Ordering::Relaxed),
        0,
        "the request was sent twice"
    );
    let record = h.usage_record().await;
    assert_eq!(record["failovers"].as_array().unwrap().len(), 1);
    assert_eq!(record["upstream_error"], "closed");
}

/// The upstream `a` over TLS and HTTP/2, the plain upstream `b` second.
async fn over_http2(a: SocketAddr, ca: &TestCa, b: SocketAddr) -> Harness {
    let config = two_upstreams(1024, &over_tls(&anthropic(a)), &anthropic(b));
    launch(&config, trusting(ca, "key-a")).await
}

/// A stream the upstream refused was not processed (RFC 9113, section 8.7),
/// so it moves on even though the upstream read the whole body.
#[tokio::test]
async fn a_refused_http2_stream_moves_the_request_on() {
    let ca = Arc::new(TestCa::generate());
    for (refusing, how) in [
        (
            goaway_after_request(Arc::clone(&ca), 0, 0x0).await,
            "GOAWAY",
        ),
        (
            resetting_streams(Arc::clone(&ca), h2::Reason::REFUSED_STREAM).await,
            "REFUSED_STREAM",
        ),
    ] {
        let (b, mut seen_b) = upstream(StatusCode::OK).await;
        let h = over_http2(refusing, &ca, b).await;
        h.send_ok(BODY).await;
        assert_eq!(seen_b.recv().await.unwrap(), BODY, "{how}: the same bytes");
        let record = h.usage_record().await;
        assert_eq!(record["upstream"], "b", "{how}");
        assert_eq!(
            record["failovers"],
            serde_json::json!([{"upstream": "a", "reason": "refused_stream"}]),
            "{how}"
        );
    }
}

/// A `GOAWAY` that covers the request's stream, then the connection's end,
/// or a stream reset for another reason: the upstream may have processed
/// the request, so it is answered as it is.
#[tokio::test]
async fn a_stream_the_upstream_may_have_processed_is_not_failed_over() {
    let ca = Arc::new(TestCa::generate());
    for (failing, kind) in [
        (
            goaway_after_request(Arc::clone(&ca), 1, 0x0).await,
            "closed",
        ),
        (
            resetting_streams(Arc::clone(&ca), h2::Reason::INTERNAL_ERROR).await,
            "stream_reset",
        ),
    ] {
        let hits = Arc::new(AtomicUsize::new(0));
        let (b, _seen_b) = counted(StatusCode::OK, &hits).await;
        let h = over_http2(failing, &ca, b).await;
        let res = h.send(messages(), BODY).await;
        assert_eq!(res.status(), StatusCode::BAD_GATEWAY, "{kind}");
        read_body(res).await;
        assert_eq!(hits.load(Ordering::Relaxed), 0, "{kind}: sent twice");
        let record = h.usage_record().await;
        assert!(record.get("failovers").is_none(), "{kind}");
        assert_eq!(record["upstream_error"], kind);
    }
}

#[tokio::test]
async fn when_every_upstream_rejects_the_last_rejection_is_the_answer() {
    let (a, _seen_a) = upstream(StatusCode::TOO_MANY_REQUESTS).await;
    let last: Handler = Arc::new(|_| {
        Box::pin(async {
            let mut res = full(StatusCode::TOO_MANY_REQUESTS, r#"{"error":"from b"}"#);
            res.headers_mut()
                .insert("retry-after", "7".parse().unwrap());
            res
        })
    });
    let (b, _) = spawn_counted(last).await;
    let h = gateway(a, b).await;
    let res = h.send(messages(), BODY).await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(res.headers()["retry-after"], "7");
    assert_eq!(read_body(res).await, r#"{"error":"from b"}"#);
    let record = h.usage_record().await;
    assert_eq!(record["upstream"], "b");
    assert_eq!(
        record["failovers"],
        serde_json::json!([{"upstream": "a", "reason": "429"}])
    );
}

#[tokio::test]
async fn a_route_with_one_upstream_answers_its_rejection() {
    let h = Harness::provider_key(answering(|| full(StatusCode::TOO_MANY_REQUESTS, "{}"))).await;
    let res = h.send(messages(), BODY).await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    read_body(res).await;
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 1);
    assert!(h.usage_record().await.get("failovers").is_none());
}
