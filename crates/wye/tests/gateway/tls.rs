//! TLS upstreams, trusted roots, and upstream connection spreading.

use wye_testkit::TempDir;

use super::harness::*;

#[tokio::test]
async fn forwards_over_tls_with_http2_to_a_trusted_upstream() {
    let ca = TestCa::generate();
    let (handler, mut rx) = recording_reply(
        |seen| (seen.version, seen.headers, seen.body),
        || full(StatusCode::OK, r#"{"id":"msg_tls"}"#),
    );
    let h = Harness::start_tls(handler, &ca, true).await;
    let res = h.send(messages(), r#"{"model":"claude-x"}"#).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(read_body(res).await, r#"{"id":"msg_tls"}"#);
    let (version, headers, body) = rx.recv().await.unwrap();
    assert_eq!(version, Version::HTTP_2);
    assert_eq!(headers["x-api-key"], PROVIDER_KEY);
    assert_eq!(body, r#"{"model":"claude-x"}"#);
}

#[tokio::test]
async fn untrusted_upstream_certificate_is_rejected() {
    let ca = TestCa::generate();
    let h = Harness::start_tls(ok(), &ca, false).await;
    let res = h.send(messages(), "{}").await;
    assert_eq!(res.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 0);
    let record = h.usage_record().await;
    assert_eq!(record["outcome"], "upstream_error");
    assert_eq!(
        record["upstream_error"], "connect_tls",
        "a failed TLS handshake"
    );
}

#[test]
fn ca_file_resolves_relative_to_the_config_directory() {
    let ca = TestCa::generate();
    let dir = TempDir::new("ca");
    std::fs::create_dir_all(dir.join("certs")).unwrap();
    std::fs::write(dir.join("certs/ca.pem"), ca.ca_pem()).unwrap();
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:0\"\n[[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\n\
         provider_key = \"caller\"\nca_file = \"certs/ca.pem\"",
    )
    .unwrap();

    let resources = Resources::resolve(&config, &dir, None, None).unwrap();
    assert_eq!(resources.upstreams[0].extra_roots, vec![ca.ca_cert()]);

    std::fs::write(dir.join("certs/ca.pem"), "not a certificate").unwrap();
    let err = Resources::resolve(&config, &dir, None, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("no PEM certificates found"), "{err}");
}

#[tokio::test]
async fn concurrent_streams_beyond_one_connection_limit_are_not_queued() {
    const PEER_LIMIT: u32 = 4;
    const STREAMS: usize = 10;
    let ca = TestCa::generate();
    // Streams stay open until the test ends, holding their HTTP/2 stream slots.
    let (handler, open) = held_open();
    let h = Harness::start_tls_with(handler, &ca, true, Some(PEER_LIMIT), "").await;

    // Each response keeps its stream open, so stream n needs a free slot while n-1 are held.
    let mut responses = Vec::new();
    for _ in 0..STREAMS {
        let res = h.send(messages(), "{}").await;
        assert_eq!(res.status(), StatusCode::OK);
        responses.push(res);
    }
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), STREAMS);
    drop(open);
}

#[tokio::test]
async fn http_version_pins_the_upstream_protocol() {
    for (extra, expected) in [
        ("", Version::HTTP_2),
        ("http_version = \"1.1\"", Version::HTTP_11),
    ] {
        let ca = TestCa::generate();
        let (handler, mut rx) = recording(|seen| seen.version);
        let h = Harness::start_tls_with(handler, &ca, true, None, extra).await;
        let res = h.send(messages(), "{}").await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), expected, "{extra:?}");
    }
}

/// What a stalled client can hold back is its own stream's window, 256 KiB,
/// and never the connection's, which has room for thousands of them. hyper's
/// own 5 MiB would be full after twenty on one connection, and every other
/// client on it would wait.
#[tokio::test]
async fn a_connection_has_room_for_every_stalled_stream() {
    const INITIAL_WINDOW_SIZE: u16 = 0x4;
    let ca = Arc::new(TestCa::generate());
    let (addr, frames) = first_frames(Arc::clone(&ca)).await;
    let resources = with_upstreams(vec![trusting(&ca, PROVIDER_KEY)]);
    let config = config("", &over_tls(&upstream(addr, "")));
    let h = Harness::launch_config(&config, resources, Arc::default()).await;
    let res = h.send(messages(), "{}").await;
    assert_eq!(res.status(), StatusCode::BAD_GATEWAY, "the peer hung up");

    let frames = frames.await.unwrap();
    let number = |bytes: &[u8]| u32::from_be_bytes(bytes.try_into().unwrap());
    let stream_window = frames
        .iter()
        .filter(|f| f.kind == H2Frame::SETTINGS)
        .flat_map(|f| f.payload.chunks(6))
        .find(|setting| setting[..2] == INITIAL_WINDOW_SIZE.to_be_bytes())
        .map(|setting| number(&setting[2..]));
    assert_eq!(stream_window, Some(256 * 1024), "{frames:?}");
    // The connection starts with 65,535 bytes, whatever the settings say.
    let connection_window = 65_535
        + frames
            .iter()
            .filter(|f| f.kind == H2Frame::WINDOW_UPDATE && f.stream == 0)
            .map(|f| number(&f.payload))
            .sum::<u32>();
    assert_eq!(connection_window, (1 << 31) - 1, "the most HTTP/2 allows");
}

/// Four on each connection, so together they stay below hyper's own window
/// for it: what it takes to fill that one is in the test above.
#[tokio::test]
async fn clients_that_stop_reading_do_not_stall_other_streams() {
    const STALLED: usize = 256;
    let ca = TestCa::generate();
    let large = Bytes::from(vec![b'x'; 16 << 20]);
    let handler: Handler = Arc::new(move |seen: Seen| {
        let body = if seen.body.is_empty() {
            Bytes::from_static(b"{}")
        } else {
            large.clone()
        };
        Box::pin(async move { Response::new(Either::Left(Full::new(body))) })
    });
    let h = Harness::start_tls(handler, &ca, true).await;
    let mut stalled = Vec::new();
    for _ in 0..STALLED {
        stalled.push(h.send(messages(), "stall").await);
    }
    // Let the stalled responses fill every buffer on the way.
    tokio::time::sleep(Duration::from_millis(500)).await;

    let res = h.send(messages(), "").await;
    let body = tokio::time::timeout(WAIT, read_body(res)).await;
    assert_eq!(body.expect("stalled by other clients"), "{}");
    drop(stalled);
}
