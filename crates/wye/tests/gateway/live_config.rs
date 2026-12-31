//! A config that changes while the gateway runs.

use wye_testkit::TempDir;

use super::{
    cli::{Running, listens_on, post, wye},
    harness::*,
    usage_log::USAGE_STREAM,
};

/// A request keeps the config of the moment when it came, up to its record.
#[tokio::test]
async fn a_change_applies_from_the_next_request_on() {
    let (tx, rx) = mpsc::channel(1);
    let (before, _) = spawn_counted(once(rx, async |rx| sse(channel(rx)))).await;
    let answer = || sse(full(StatusCode::OK, USAGE_STREAM));
    let (after, _) = spawn_counted(answering(answer)).await;
    let priced = |provider: SocketAddr, version: &str| {
        let pricing = format!(
            "[pricing]\nversion = \"{version}\"\n[[pricing.prices]]\n\
             models = [\"claude-test\"]\ninput = \"1.00\"\noutput = \"10.00\"\n"
        );
        config("", &upstream(provider, &pricing))
    };
    let first = priced(before, "before");
    let h = Harness::launch_config(&first, keyed_resources(), Arc::default()).await;
    let running = h.send(messages(), "{}").await;

    h.change(&priced(after, "after"), keyed_resources());
    let next = h.send(messages(), "{}").await;
    assert_eq!(read_body(next).await, USAGE_STREAM);
    assert_eq!(h.usage_record().await["pricing_version"], "after");

    tx.send(USAGE_STREAM.into()).await.unwrap();
    drop(tx);
    assert_eq!(read_body(running).await, USAGE_STREAM);
    assert_eq!(h.usage_record().await["pricing_version"], "before");
}

/// Clients keep their connections over a change, and a connection that waited
/// for the old limit gets the new one.
#[tokio::test]
async fn a_change_reaches_the_connections_that_are_open() {
    const POST: &[u8] =
        b"POST /v1/messages HTTP/1.1\r\nhost: localhost\r\ncontent-length: 2\r\n\r\n{}";
    async fn status(stream: &mut tokio::net::TcpStream) -> String {
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).await.unwrap();
        line
    }
    let h = Harness::with_server_config(ok(), "max_concurrent_requests = 1").await;
    let mut open = h.raw(b"").await;
    let _idle = h.raw(b"").await;
    let mut third = h.raw(POST).await;
    let waits = tokio::time::timeout(QUIET, status(&mut third)).await;
    assert!(waits.is_err(), "{waits:?}");

    let rest = upstream(h.gateway, &auth_section(""));
    let changed = config("max_concurrent_requests = 2", &rest);
    h.change(&changed, keyed_resources());
    tokio::io::AsyncWriteExt::write_all(&mut open, POST)
        .await
        .unwrap();
    for stream in [&mut third, &mut open] {
        let status = tokio::time::timeout(WAIT, status(stream)).await.unwrap();
        assert_eq!(status, "HTTP/1.1 401 Unauthorized\r\n");
    }
}

/// The files themselves, with the command that adds a token.
#[tokio::test]
async fn a_saved_config_applies_within_seconds() {
    let (upstream, _) = spawn_counted(ok()).await;
    let dir = TempDir::new("live-config");
    let config = dir.join("wye.toml");
    std::fs::write(&config, self::config("", &self::upstream(upstream, ""))).unwrap();
    let mut serve = wye();
    serve
        .arg("serve")
        .env("WYE_HOME", &*dir)
        .env("UNUSED", PROVIDER_KEY);
    let mut running = Running::spawn(serve);
    // Off the runtime, which also serves the upstream.
    let said = tokio::task::spawn_blocking(move || {
        let mut said = running.stderr_lines();
        let addr = listens_on(&said.next().unwrap());
        let status = || {
            let mut answer = String::new();
            std::io::Read::read_to_string(&mut post(addr), &mut answer).unwrap();
            answer.lines().next().unwrap().to_owned()
        };
        assert_eq!(status(), "HTTP/1.1 200 OK");

        let path = config.to_str().unwrap();
        let added = wye().args(["token", "alice", "-c", path]).output().unwrap();
        assert!(added.status.success(), "{added:?}");
        let applies = said.next().unwrap();
        assert_eq!(status(), "HTTP/1.1 401 Unauthorized");

        // A mistake leaves the token in force.
        let text = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, format!("no_such_section = 1\n{text}")).unwrap();
        let refused = said.next().unwrap();
        assert_eq!(status(), "HTTP/1.1 401 Unauthorized");
        [applies, refused].map(|line| line.replace(path, "<config>"))
    })
    .await
    .unwrap();
    assert_eq!(said[0], "wye: the change to <config> applies from now on");
    assert!(
        said[1].starts_with(
            "wye: the change to <config> doesn't apply, and the gateway goes on as before: \
             <config>: "
        ),
        "{}",
        said[1]
    );
}

/// Keys that end, one of them in a header of its own, and the commands that
/// print the next ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_prints_the_next_key_while_the_gateway_runs() {
    let exported_with = Arc::new(std::sync::Mutex::new(Vec::new()));
    // A provider that answers with the keys it got, and the collector.
    let collector = Arc::clone(&exported_with);
    let services: Handler = Arc::new(move |seen| {
        let key = |name| seen.headers.get(name).map(|key| key.as_bytes().to_vec());
        let answer = match (key("x-api-key"), key("x-gateway")) {
            (Some(key), Some(gateway)) => [key, gateway].join(&b' '),
            _ => {
                *collector.lock().unwrap() = key("api-key").unwrap();
                Vec::new()
            }
        };
        Box::pin(async { full(StatusCode::OK, answer) })
    });
    let (services, _) = spawn_counted(services).await;
    let dir = TempDir::new("live-key");
    // Never a file that is half written.
    let save = |key: &str| {
        std::fs::write(dir.join("next"), key).unwrap();
        std::fs::rename(dir.join("next"), dir.join("key")).unwrap();
    };
    save("one\n");
    let command = "{ command = \"cat key\", every = \"1s\" }";
    let provider = upstream(services, &format!("headers = {{ x-gateway = {command} }}"))
        .replace("{ env = \"UNUSED\" }", command);
    let telemetry = format!(
        "[telemetry]\notlp_endpoint = \"http://{services}\"\n\
         otlp_headers = {{ command = \"key=$(cat key) && echo api-key=$key\", every = \"1s\" }}\n"
    );
    let sections = format!("{provider}{telemetry}");
    std::fs::write(dir.join("wye.toml"), config("", &sections)).unwrap();
    let mut serve = wye();
    serve.arg("serve").env("WYE_HOME", &*dir);
    let mut running = Running::spawn(serve);
    // The runtime goes on, since it serves the provider.
    tokio::task::block_in_place(|| {
        let mut said = running.stderr_lines();
        let addr = listens_on(&said.next().unwrap());
        let keys = || {
            let mut answer = String::new();
            std::io::Read::read_to_string(&mut post(addr), &mut answer).unwrap();
            answer.rsplit_once("\r\n\r\n").unwrap().1.to_owned()
        };
        assert_eq!(keys(), "one one");
        save("two\n");
        let all = || keys() == "two two" && *exported_with.lock().unwrap() == b"two";
        let deadline = std::time::Instant::now() + 6 * WAIT;
        while !all() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(50));
        }

        // A change can come between the commands of a second, so any of them
        // can be the first to notice.
        let mut three_lines = || {
            let mut lines = [(); 3].map(|()| said.next().unwrap());
            lines.sort();
            lines
        };
        std::fs::remove_file(dir.join("key")).unwrap();
        let settings = [
            "telemetry: otlp_headers",
            "upstreams \"anthropic\": headers \"x-gateway\": value",
            "upstreams \"anthropic\": provider_key",
        ];
        for (why, setting) in three_lines().iter().zip(settings) {
            let expected = format!(
                "wye: no new key, so the old one stays in use: {setting}: \
                 the command failed (exit status: 1): cat: key: "
            );
            assert!(why.starts_with(&expected), "{why}");
        }
        assert_eq!(keys(), "two two");
        save("three\n");
        assert_eq!(
            three_lines(),
            [
                "wye: there is a new key again: telemetry",
                "wye: there is a new key again: upstreams \"anthropic\"",
                "wye: there is a new key again: upstreams \"anthropic\": headers \"x-gateway\"",
            ]
        );
        assert_eq!(keys(), "three three");
    });
}
