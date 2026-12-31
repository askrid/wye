//! After the host sleeps, connections pooled before the sleep are not
//! reused: the provider has dropped them while the host slept.

use super::harness::*;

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

async fn send_ok(h: &Harness) {
    let res = h.send(messages(), "{}").await;
    assert_eq!(res.status(), StatusCode::OK);
    read_body(res).await;
}

#[tokio::test]
async fn after_a_sleep_the_next_request_opens_a_new_connection_once() {
    let ca = TestCa::generate();
    let (upstream, connections) = counting_connections(&ca).await;
    let resources = with_upstreams(vec![UpstreamResources {
        auth: UpstreamAuth::api_key(PROVIDER_KEY).unwrap(),
        extra_roots: vec![ca.ca_cert()],
    }]);
    let entry = format!(
        "[[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://{upstream}\"\nprovider_key = {{ env = \"UNUSED\" }}\n"
    );
    let h = Harness::launch_config(&config("", &entry), resources, Arc::default()).await;
    let opened = || connections.load(Ordering::Relaxed);

    send_ok(&h).await;
    send_ok(&h).await;
    assert_eq!(opened(), 1, "awake, sequential requests share a connection");

    h.state.host_slept(Duration::from_secs(600));
    send_ok(&h).await;
    assert_eq!(opened(), 2, "after a sleep, a new connection");
    send_ok(&h).await;
    send_ok(&h).await;
    assert_eq!(opened(), 2, "renewed once: the new connection is reused");
}
