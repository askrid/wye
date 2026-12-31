//! The address where Prometheus reads the metrics.

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use wye_testkit::TempDir;

use super::{
    cli::{serve_by, wye},
    harness::*,
};

const SECTION: &str = "[telemetry]\nprometheus_listen = \"127.0.0.1:0\"\n";

/// What the address answers to `request`, up to the end of the connection.
/// Prometheus in a container asks for its host under a name like this.
async fn answer(h: &Harness, request: &str) -> String {
    let mut stream = TcpStream::connect(h.prometheus.unwrap()).await.unwrap();
    let request = format!("{request} HTTP/1.1\r\nhost: host.docker.internal\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    tokio::time::timeout(WAIT, stream.read_to_string(&mut answer))
        .await
        .unwrap()
        .unwrap();
    answer
}

/// The metrics now.
async fn metrics(h: &Harness) -> String {
    let answer = answer(h, "GET /metrics").await;
    let (head, text) = answer.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    text.to_owned()
}

#[tokio::test]
async fn the_metrics_are_all_that_is_at_the_address() {
    let h = Harness::keyed(ok(), SECTION).await;
    read_body(h.send(messages(), "{}").await).await;
    h.usage_record().await;
    let read = answer(&h, "GET /metrics").await;
    let (head, text) = read.split_once("\r\n\r\n").unwrap();
    assert!(
        head.starts_with("HTTP/1.1 200 OK\r\n")
            && head.contains("\r\ncontent-type: text/plain; version=0.0.4; charset=utf-8\r\n"),
        "{head}"
    );
    let request = "\nwye_requests_total{http_route=\"/v1/messages\",wye_upstream=\"anthropic\",\
                   http_response_status_code=\"200\",wye_outcome=\"completed\"} 1\n";
    assert!(text.contains(request), "{text}");
    let without = |head: &str| head.split("date: ").next().unwrap().to_owned();
    let only_head = answer(&h, "HEAD /metrics").await;
    assert_eq!(without(&only_head), without(head));
    assert!(only_head.ends_with("\r\n\r\n"), "{only_head}");

    for other in ["GET /", "GET /v1/models", "POST /metrics"] {
        let refused = answer(&h, other).await;
        assert!(
            refused.starts_with("HTTP/1.1 404 Not Found\r\n")
                && refused.ends_with("\r\n\r\nthe metrics are at /metrics\n"),
            "{other}: {refused}"
        );
    }
    let elsewhere = h.send(Request::get("/metrics"), "").await;
    assert_eq!(elsewhere.status(), StatusCode::NOT_FOUND);
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 1);
}

/// A change to the config is no reset, and a request that the old gateway
/// still answers counts like the others, also against the new limit.
#[tokio::test]
async fn the_metrics_go_on_when_the_config_changes() {
    let (handler, _open) = held_open();
    let (provider, _) = spawn_counted(handler).await;
    let entry = upstream(provider, SECTION);
    let h = Harness::launch_config(&config("", &entry), keyed_resources(), Arc::default()).await;
    let running = h.send(messages(), "{}").await;

    h.change(
        &config("max_concurrent_requests = 1", &entry),
        keyed_resources(),
    );
    let refused = h.send(messages(), "{}").await;
    assert_eq!(refused.status().as_u16(), 529);
    h.usage_record().await;
    let text = metrics(&h).await;
    assert!(text.ends_with("\nwye_requests_active 1\n"), "{text}");

    drop(running);
    h.usage_record().await;
    let text = metrics(&h).await;
    for ends in [
        "http_response_status_code=\"529\",wye_outcome=\"refused\"} 1\n",
        "http_response_status_code=\"200\",wye_outcome=\"cancelled\"} 1\n",
        "\nwye_requests_active 0\n",
    ] {
        assert!(text.contains(ends), "{ends}---\n{text}");
    }
}

/// A log that nobody reads fills its pipe, 64 KiB here, and its write waits.
#[tokio::test]
async fn a_blocked_log_leaves_the_metrics_running() {
    const REQUESTS: usize = 400;
    let h = Harness::keyed(ok(), SECTION).await;
    for _ in 0..REQUESTS {
        read_body(h.send(messages(), "{}").await).await;
    }
    let all = format!("wye_outcome=\"completed\"}} {REQUESTS}\n");
    let counted = async {
        while !metrics(&h).await.contains(&all) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(WAIT, counted)
        .await
        .expect("every request is counted");
}

/// So that Prometheus sees how the last requests end.
#[tokio::test]
async fn the_metrics_can_be_read_until_the_gateway_has_stopped() {
    let (handler, _open) = held_open();
    let mut h = Harness::keyed(handler, SECTION).await;
    let running = h.send(messages(), "{}").await;
    h.begin_shutdown();
    let closed = async {
        while TcpStream::connect(h.gateway).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(WAIT, closed).await.unwrap();
    let text = metrics(&h).await;
    assert!(text.ends_with("\nwye_requests_active 1\n"), "{text}");

    drop(running);
    let written = tokio::time::timeout(WAIT, &mut h.served).await.unwrap();
    assert!(written.unwrap(), "the log is written out");
    assert!(TcpStream::connect(h.prometheus.unwrap()).await.is_err());
}

/// Whoever reaches the address can't take the sockets from the requests.
#[tokio::test]
async fn connections_that_ask_nothing_are_few_and_short() {
    let h = Harness::keyed(ok(), SECTION).await;
    let mut idle = Vec::new();
    for _ in 0..16 {
        idle.push(TcpStream::connect(h.prometheus.unwrap()).await.unwrap());
    }
    let mut waiting = std::pin::pin!(metrics(&h));
    assert!(
        tokio::time::timeout(QUIET, &mut waiting).await.is_err(),
        "a 17th connection was served"
    );
    drop(idle.pop());
    waiting.await;

    tokio::time::pause();
    let ten_seconds = Duration::from_secs(10);
    let start = tokio::time::Instant::now();
    let mut said = Vec::new();
    for mut stream in idle {
        tokio::time::timeout(ten_seconds, stream.read_to_end(&mut said))
            .await
            .expect("closed within ten seconds")
            .unwrap();
    }
    assert!(start.elapsed() > ten_seconds / 2, "{:?}", start.elapsed());
}

/// The first message is where one learns the address, and `wye status` too.
#[test]
fn the_first_message_says_where_the_metrics_are() {
    use std::io::{Read, Write};

    let nowhere = ([127, 0, 0, 1], 9).into();
    let dir = TempDir::new("prometheus");
    let mut running = serve_by(wye(), &dir, nowhere, SECTION, &[]);
    let line = running.stderr_line();
    let (_, metrics) = line.split_once(", metrics at http://").unwrap();
    let address = metrics.strip_suffix("/metrics)").unwrap();
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    write!(stream, "GET /metrics HTTP/1.1\r\nhost: {address}\r\n\r\n").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");

    let taken = SECTION.replace("127.0.0.1:0", address);
    let dir = TempDir::new("prometheus-taken");
    assert_eq!(
        serve_by(wye(), &dir, nowhere, &taken, &[]).stderr_line(),
        format!(
            "wye: cannot listen on {address}: the port is in use. `wye status` shows whether \
             another wye has it. If not, set another port with `prometheus_listen` under \
             [telemetry] in the config"
        )
    );
}
