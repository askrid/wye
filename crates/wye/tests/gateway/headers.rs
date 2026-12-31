//! The `headers` that the config adds to an upstream's requests.

use super::harness::*;

/// A gateway with `entries` for the providers, which need no key here since
/// they are on this machine.
async fn gateway(entries: &str) -> Harness {
    let config = config("", entries);
    let parsed = Config::from_toml_str(&config).unwrap();
    let resources = Resources::resolve(&parsed, std::path::Path::new("/"), None, None).unwrap();
    Harness::launch_config(&config, resources, Arc::default()).await
}

/// All that `headers` have as `name`.
fn values<'h>(headers: &'h HeaderMap, name: &str) -> Vec<&'h str> {
    let values = headers.get_all(name).iter();
    values.map(|value| value.to_str().unwrap()).collect()
}

/// A gateway between Wye and the provider can have a login of its own.
#[tokio::test]
async fn the_config_wins_over_the_caller() {
    let dir = wye_testkit::TempDir::new("headers");
    let [key, login] = [("key", "sk-provider\n"), ("login", "Bearer company\n")].map(|file| {
        std::fs::write(dir.join(file.0), file.1).unwrap();
        dir.join(file.0).display().to_string()
    });
    let (handler, mut rx) = recording(|seen| seen.headers);
    let (addr, _) = spawn_counted(handler).await;
    let h = gateway(&format!(
        "[[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://{addr}\"\n\
         provider_key = {{ file = \"{key}\" }}\n\
         headers = {{ X-Team = \"search\", x-forwarded-for = \"wye\", \
         authorization = {{ file = \"{login}\" }} }}\n"
    ))
    .await;
    let request = messages()
        .header("x-team", "my own")
        .header("x-team", "and another")
        .header("x-other", "stays")
        .header("x-forwarded-for", "192.0.2.1")
        .header("authorization", "Bearer callers-own");
    let res = h.send(request, "{}").await;
    assert_eq!(res.status(), StatusCode::OK);
    read_body(res).await;
    let headers = rx.recv().await.unwrap();
    for (name, value) in [
        ("x-team", "search"),
        ("x-forwarded-for", "wye"),
        ("authorization", "Bearer company"),
        ("x-api-key", "sk-provider"),
        ("x-other", "stays"),
    ] {
        assert_eq!(values(&headers, name), [value], "{name}");
    }
}

/// What one provider gets, a token perhaps, is none of the next one's
/// business.
#[tokio::test]
async fn failover_leaves_an_upstreams_headers_behind() {
    let (busy, mut first) = recording_reply(
        |seen| seen.headers,
        || full(StatusCode::TOO_MANY_REQUESTS, "{}"),
    );
    let (handler, mut second) = recording(|seen| seen.headers);
    let [(a, _), (b, _)] = [spawn_counted(busy).await, spawn_counted(handler).await];
    let h = gateway(&format!(
        "[[upstreams]]\nid = \"a\"\nprovider = \"anthropic\"\nbase_url = \"http://{a}\"\n\
         headers = {{ x-account = \"a\", x-only-a = \"a\", x-team = \"a\" }}\n\
         [[upstreams]]\nid = \"b\"\nprovider = \"anthropic\"\nbase_url = \"http://{b}\"\n\
         standby = true\nheaders = {{ x-account = \"b\" }}\n"
    ))
    .await;
    let res = h.send(messages().header("x-team", "mine"), "{}").await;
    assert_eq!(res.status(), StatusCode::OK);
    read_body(res).await;
    let (first, second) = (first.recv().await.unwrap(), second.recv().await.unwrap());
    for (name, at_a, at_b) in [
        ("x-account", &["a"][..], &["b"][..]),
        ("x-only-a", &["a"], &[]),
        ("x-team", &["a"], &["mine"]),
    ] {
        assert_eq!(values(&first, name), at_a, "{name}");
        assert_eq!(values(&second, name), at_b, "{name}");
    }
}
