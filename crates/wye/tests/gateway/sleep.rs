//! After the host sleeps, connections pooled before the sleep are not
//! reused: the provider has dropped them while the host slept.

use std::{sync::atomic::AtomicU64, time::SystemTime};

use super::harness::*;

/// How many seconds the host has slept: how far its wall clock is ahead of
/// its monotonic clock.
static SLEPT: AtomicU64 = AtomicU64::new(0);

/// The wall clock of a host that slept for [`SLEPT`].
fn wall_clock() -> SystemTime {
    SystemTime::now() + Duration::from_secs(SLEPT.load(Ordering::Relaxed))
}

/// The mock upstream over TLS and HTTP/2, the production shape, behind a
/// relay that counts the connections made to it.
async fn counting_connections(ca: &TestCa) -> (SocketAddr, Arc<AtomicUsize>) {
    let ok = answering(|| json(full(StatusCode::OK, "{}")));
    let upstream = spawn_upstream(ok, Arc::default(), Some(ca), None).await;
    let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = relay.local_addr().unwrap();
    let connections = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&connections);
    tokio::spawn(async move {
        while let Ok((mut inbound, _)) = relay.accept().await {
            counted.fetch_add(1, Ordering::Relaxed);
            tokio::spawn(async move {
                let mut outbound = tokio::net::TcpStream::connect(upstream).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
            });
        }
    });
    (addr, connections)
}

#[tokio::test]
async fn after_a_sleep_the_next_request_opens_a_new_connection_once() {
    let ca = TestCa::generate();
    let (upstream, connections) = counting_connections(&ca).await;
    let resources = with_upstreams(vec![trusting(&ca, PROVIDER_KEY)]);
    let config = config("", &over_tls(&self::upstream(upstream, "")));
    let h = Harness::launch_adjusted(&config, resources, Arc::default(), |gateway| {
        gateway.with_wall_clock(wall_clock)
    })
    .await;
    let opened = || connections.load(Ordering::Relaxed);

    h.send_ok("{}").await;
    h.send_ok("{}").await;
    assert_eq!(opened(), 1, "awake, sequential requests share a connection");

    SLEPT.store(600, Ordering::Relaxed);
    // The watch looks once a second.
    let noticed = async {
        while opened() == 1 {
            h.send_ok("{}").await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(WAIT, noticed)
        .await
        .expect("a new connection after a sleep");
    h.send_ok("{}").await;
    h.send_ok("{}").await;
    assert_eq!(opened(), 2, "renewed once: the new connection is reused");
}
