//! Why an upstream gave no usable response, as records name it: one test per
//! cause a local upstream can produce on demand. Each upstream here does one
//! thing wrong, by hand where hyper would not.

use std::net::SocketAddr;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::harness::*;

/// A gateway whose one upstream is at `base_url`, trusting `ca`, with
/// `lines` in its entry.
async fn gateway(base_url: &str, ca: Option<&TestCa>, lines: &str) -> Harness {
    let resources = with_upstreams(vec![UpstreamResources {
        auth: UpstreamAuth::api_key(PROVIDER_KEY).unwrap(),
        extra_roots: ca.map(TestCa::ca_cert).into_iter().collect(),
    }]);
    let entry = format!(
        "[[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"{base_url}\"\nprovider_key = {{ env = \"UNUSED\" }}\n{lines}\n"
    );
    Harness::launch_config(&config("", &entry), resources, Arc::default()).await
}

/// The record of a request Wye answered with `status` itself, because its
/// upstream gave no usable response.
async fn upstream_error(h: &Harness, status: StatusCode) -> serde_json::Value {
    let res = h.send(messages(), "{}").await;
    assert_eq!(res.status(), status);
    read_body(res).await;
    let record = h.usage_record().await;
    assert_eq!(record["outcome"], "upstream_error");
    assert_eq!(record["status"], status.as_u16());
    record
}

/// A plain upstream that reads each request whole (the `{}` body ends it),
/// then hands the connection to `then`.
async fn by_hand<F, Fut>(then: F) -> SocketAddr
where
    F: Fn(TcpStream) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = stream.read(&mut buf).await {
                request.extend_from_slice(&buf[..n]);
                if request.ends_with(b"\r\n\r\n{}") {
                    break;
                }
            }
            tokio::spawn(then(stream));
        }
    });
    addr
}

#[tokio::test]
async fn a_refused_connection_is_connect_refused() {
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = closed.local_addr().unwrap();
    drop(closed);
    let h = gateway(&format!("http://{addr}"), None, "").await;
    let record = upstream_error(&h, StatusCode::BAD_GATEWAY).await;
    assert_eq!(record["upstream_error"], "connect_refused");
    assert!(record.get("h2_error_code").is_none());
}

/// `.invalid` never resolves (RFC 6761), and resolvers answer so locally.
#[tokio::test]
async fn a_host_name_that_does_not_resolve_is_connect_dns() {
    let h = gateway("https://wye-test.invalid", None, "").await;
    let record = upstream_error(&h, StatusCode::BAD_GATEWAY).await;
    assert_eq!(record["upstream_error"], "connect_dns");
}

#[tokio::test]
async fn a_stalled_tls_handshake_is_connect_timeout() {
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = silent.local_addr().unwrap();
    let _accepting = tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((stream, _)) = silent.accept().await {
            open.push(stream);
        }
    });
    let h = gateway(&format!("https://{addr}"), None, "connect_timeout = \"1s\"").await;
    let record = upstream_error(&h, StatusCode::BAD_GATEWAY).await;
    assert_eq!(record["upstream_error"], "connect_timeout");
}

#[tokio::test]
async fn an_upstream_that_closes_before_its_headers_is_closed() {
    let addr = by_hand(|stream| async move { drop(stream) }).await;
    let h = gateway(&format!("http://{addr}"), None, "").await;
    let record = upstream_error(&h, StatusCode::BAD_GATEWAY).await;
    assert_eq!(record["upstream_error"], "closed");
}

#[tokio::test]
async fn an_upstream_that_resets_before_its_headers_is_reset() {
    let addr = by_hand(|stream| async move {
        // A zero linger closes with RST instead of FIN.
        socket2::SockRef::from(&stream)
            .set_linger(Some(Duration::ZERO))
            .unwrap();
        drop(stream);
    })
    .await;
    let h = gateway(&format!("http://{addr}"), None, "").await;
    let record = upstream_error(&h, StatusCode::BAD_GATEWAY).await;
    assert_eq!(record["upstream_error"], "reset");
}

#[tokio::test]
async fn an_upstream_that_answers_with_no_http_is_protocol() {
    let addr = by_hand(|mut stream| async move {
        let _ = stream.write_all(b"SSH-2.0-not-http\r\n\r\n").await;
        let _ = stream.flush().await;
        tokio::time::sleep(WAIT).await;
    })
    .await;
    let h = gateway(&format!("http://{addr}"), None, "").await;
    let record = upstream_error(&h, StatusCode::BAD_GATEWAY).await;
    assert_eq!(record["upstream_error"], "protocol");
}

#[tokio::test]
async fn an_http2_stream_reset_is_stream_reset_with_its_code() {
    let ca = Arc::new(TestCa::generate());
    let addr = resetting_streams(Arc::clone(&ca), h2::Reason::INTERNAL_ERROR).await;
    let h = gateway(&format!("https://{addr}"), Some(&ca), "").await;
    let record = upstream_error(&h, StatusCode::BAD_GATEWAY).await;
    assert_eq!(record["upstream_error"], "stream_reset");
    assert_eq!(record["h2_error_code"], "INTERNAL_ERROR");
}

#[tokio::test]
async fn an_http2_goaway_refusing_the_request_is_goaway_with_its_code() {
    let ca = Arc::new(TestCa::generate());
    let addr = goaway_after_request(Arc::clone(&ca), 0, 0xb).await;
    let h = gateway(&format!("https://{addr}"), Some(&ca), "").await;
    let record = upstream_error(&h, StatusCode::BAD_GATEWAY).await;
    assert_eq!(record["upstream_error"], "goaway");
    assert_eq!(record["h2_error_code"], "ENHANCE_YOUR_CALM");
}

/// After the headers Wye cannot answer with its own status: the record says
/// whether the response was cut, and why.
#[tokio::test]
async fn a_record_says_how_a_response_ended() {
    for (rest, outcome, why) in [
        ("", "truncated", Some("closed")),
        ("no size\r\n", "truncated", Some("protocol")),
        ("0\r\nchecksum: 1\r\n\r\n", "completed", None),
    ] {
        let addr = by_hand(move |mut stream| async move {
            let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                        transfer-encoding: chunked\r\n\r\n2\r\n{\"\r\n";
            let _ = stream.write_all(format!("{head}{rest}").as_bytes()).await;
            drop(stream);
        })
        .await;
        let h = gateway(&format!("http://{addr}"), None, "").await;
        let res = h.send(messages(), "{}").await;
        assert_eq!(res.status(), StatusCode::OK);
        let body = tokio::time::timeout(WAIT, res.into_body().collect())
            .await
            .unwrap();
        assert_eq!(body.is_ok(), why.is_none(), "the client sees the same");
        let record = h.usage_record().await;
        assert_eq!(record["outcome"], outcome);
        assert_eq!(record["upstream_error"].as_str(), why);
    }
}
