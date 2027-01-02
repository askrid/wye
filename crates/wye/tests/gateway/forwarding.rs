//! Request forwarding, credential replacement, errors, and local endpoints.

use wye_testkit::TempDir;

use super::harness::*;

#[tokio::test]
async fn forwards_request_unchanged_and_replaces_credential() {
    let (handler, mut rx) = recording_reply(
        |seen| seen,
        || {
            let mut res = full(StatusCode::OK, r#"{"id":"msg_1"}"#);
            res.headers_mut()
                .insert("request-id", "req_1".parse().unwrap());
            res.headers_mut().insert(
                "anthropic-ratelimit-unified-status",
                "allowed".parse().unwrap(),
            );
            res
        },
    );
    let h = Harness::provider_key(handler).await;

    let res = h
        .send(
            messages()
                .header("authorization", "Bearer caller-token")
                .header("x-api-key", "caller-key")
                .header("connection", "x-hop")
                .header("x-hop", "1")
                .header("accept-encoding", "gzip, deflate, br, zstd"),
            r#"{"model":"claude-x","unknown_field":{"kept":true}}"#,
        )
        .await;

    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["request-id"], "req_1");
    assert_eq!(
        res.headers()["anthropic-ratelimit-unified-status"],
        "allowed"
    );
    assert_eq!(read_body(res).await, r#"{"id":"msg_1"}"#);

    let seen = rx.recv().await.unwrap();
    assert_eq!(seen.method, Method::POST);
    assert_eq!(seen.uri.path_and_query().unwrap(), "/v1/messages?beta=true");
    assert_eq!(
        seen.body,
        r#"{"model":"claude-x","unknown_field":{"kept":true}}"#
    );
    assert_eq!(seen.headers["x-api-key"], PROVIDER_KEY);
    assert!(seen.headers.get("authorization").is_none());
    assert_eq!(
        seen.headers["anthropic-beta"],
        "future-capability-2099,another"
    );
    assert_eq!(seen.headers["anthropic-version"], "2023-06-01");
    assert_eq!(seen.headers["x-claude-code-session-id"], "s-1");
    assert!(seen.headers.get("x-hop").is_none());
    // Usage is read from the response bytes, so they must not be compressed.
    assert_eq!(seen.headers["accept-encoding"], "identity");
}

#[tokio::test]
async fn the_callers_own_login_goes_on_as_it_came() {
    let (handler, mut rx) = recording(|seen| seen.headers);
    let h = Harness::passthrough(handler).await;
    let res = h
        .send(
            messages().header("authorization", "Bearer oauth-login"),
            "{}",
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    let headers = rx.recv().await.unwrap();
    assert_eq!(headers["authorization"], "Bearer oauth-login");
    assert!(headers.get("x-api-key").is_none());
}

/// Claude Code names the beta of its claude.ai login in every request. Bedrock
/// and Vertex AI refuse one with it, and Claude Code doesn't leave it out then.
#[tokio::test]
async fn the_beta_of_a_login_goes_with_the_login() {
    let (handler, mut rx) = recording(|seen| seen.headers);
    let keyed = Harness::provider_key(handler.clone()).await;
    let passthrough = Harness::passthrough(handler).await;
    for (sent, left) in [
        (
            vec!["one-2025-01-01,oauth-2025-04-20,two"],
            "one-2025-01-01,two",
        ),
        (vec!["one-2025-01-01, oauth-2025-04-20"], "one-2025-01-01"),
        (
            vec!["one-2025-01-01", "oauth-2025-04-20, two"],
            "one-2025-01-01,two",
        ),
        (vec!["oauth-2025-04-20"], ""),
        // These say nothing about a login, and stay as they came.
        (
            vec!["one-2025-01-01, not-oauth-2025"],
            "one-2025-01-01, not-oauth-2025",
        ),
    ] {
        let request = || {
            let request = Request::post("/v1/messages");
            let request = request.header("authorization", "Bearer sk-ant-oat01-login");
            sent.iter().fold(request, |request, betas| {
                request.header("anthropic-beta", *betas)
            })
        };
        let betas = |headers: &HeaderMap| {
            let lists = headers.get_all("anthropic-beta").iter();
            lists
                .map(|list| list.to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        read_body(keyed.send(request(), "{}").await).await;
        let seen = betas(&rx.recv().await.unwrap());
        let left = [left].into_iter().filter(|left| !left.is_empty());
        assert_eq!(seen, left.collect::<Vec<_>>(), "{sent:?}");
        read_body(passthrough.send(request(), "{}").await).await;
        assert_eq!(
            betas(&rx.recv().await.unwrap()),
            sent,
            "with the login itself"
        );
    }
}

/// A proxy in front of Wye says who the caller is and where they came from,
/// and one that signs people in adds their tokens.
#[tokio::test]
async fn what_a_proxy_adds_does_not_reach_the_provider() {
    const ADDED: [&str; 11] = [
        "cookie",
        "forwarded",
        "via",
        "x-real-ip",
        "x-forwarded-for",
        "x-forwarded-access-token",
        "x-auth-request-email",
        "x-amzn-oidc-accesstoken",
        "cf-access-jwt-assertion",
        "x-goog-authenticated-user-email",
        "x-ms-token-aad-access-token",
    ];
    // For the provider, though they look alike.
    const KEPT: [&str; 3] = [
        "x-amzn-bedrock-trace",
        "cf-aig-metadata",
        "x-ms-client-request-id",
    ];
    let request = || {
        let names = ADDED.iter().chain(&KEPT);
        names.fold(messages(), |req, name| req.header(*name, "1"))
    };
    let (handler, mut rx) = recording(|seen| seen.headers);
    let keyed = Harness::provider_key(handler.clone()).await;
    read_body(keyed.send(request(), "{}").await).await;
    let headers = rx.recv().await.unwrap();
    for name in ADDED {
        assert!(headers.get(name).is_none(), "{name}");
    }
    for name in KEPT {
        assert_eq!(headers[name], "1", "{name}");
    }
    // A gateway of one's own passes on what it gets.
    let passthrough = Harness::passthrough(handler).await;
    read_body(passthrough.send(request(), "{}").await).await;
    let headers = rx.recv().await.unwrap();
    for name in ADDED.iter().chain(&KEPT) {
        assert_eq!(headers[*name], "1", "{name}");
    }
}

/// Response headers naming the provider key's account.
const ACCOUNT_HEADERS: [&str; 4] = [
    "anthropic-organization-id",
    "anthropic-workspace-id",
    "openai-organization",
    "openai-project",
];

/// An upstream that names its account in every response.
fn naming_its_account() -> Handler {
    answering(|| {
        let mut res = full(StatusCode::OK, "{}");
        for name in ACCOUNT_HEADERS {
            res.headers_mut()
                .insert(name, "org-operator".parse().unwrap());
        }
        res.headers_mut()
            .insert("request-id", "req_1".parse().unwrap());
        res
    })
}

/// The operator's organization is not the token holder's business; in
/// passthrough the account is the caller's own.
#[tokio::test]
async fn the_provider_keys_account_is_not_shown_to_callers() {
    let keyed = Harness::provider_key(naming_its_account()).await;
    let res = keyed.send(messages(), "{}").await;
    assert_eq!(res.status(), StatusCode::OK);
    for name in ACCOUNT_HEADERS {
        assert!(res.headers().get(name).is_none(), "{name}");
    }
    assert_eq!(res.headers()["request-id"], "req_1");

    let passthrough = Harness::passthrough(naming_its_account()).await;
    let res = passthrough
        .send(messages().header("x-api-key", "caller-key"), "{}")
        .await;
    for name in ACCOUNT_HEADERS {
        assert_eq!(res.headers()[name], "org-operator", "{name}");
    }
}

#[tokio::test]
async fn preserves_upstream_errors() {
    let handler: Handler = Arc::new(|_| {
        Box::pin(async {
            let mut res = full(
                StatusCode::TOO_MANY_REQUESTS,
                r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
            );
            res.headers_mut()
                .insert("retry-after", "7".parse().unwrap());
            res.headers_mut()
                .insert("x-should-retry", "true".parse().unwrap());
            res
        })
    });
    let h = Harness::provider_key(handler).await;
    let res = h.send(messages(), "{}").await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(res.headers()["retry-after"], "7");
    assert_eq!(res.headers()["x-should-retry"], "true");
    assert_eq!(
        read_body(res).await,
        r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#
    );
}

#[tokio::test]
async fn oversized_body_is_rejected_before_upstream() {
    let h = Harness::provider_key(ok()).await;
    let big = "x".repeat(2048);
    let res = h.send(messages(), big).await;
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(
        read_body(res)
            .await
            .starts_with(br#"{"type":"error","error":{"type":"request_too_large""#)
    );
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 0);
}

/// Most clients read the answer only once they have sent everything. A
/// gateway that closes with the rest unread resets the connection, and they
/// see a network error in its place. On a slow line the gateway is mostly
/// waiting for the next bytes.
#[tokio::test]
async fn a_client_reads_its_refusal_after_the_whole_upload() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let h = Harness::provider_key(ok()).await;
    let upload = vec![b'x'; 4 << 20];
    for path in ["/v1/messages", "/unknown"] {
        let head = format!(
            "POST {path} HTTP/1.1\r\nhost: localhost\r\ncontent-length: {}\r\n\r\n",
            upload.len()
        );
        let mut client = h.raw(head.as_bytes()).await;
        for part in upload.chunks(1 << 20) {
            tokio::time::sleep(Duration::from_millis(100)).await;
            client.write_all(part).await.unwrap();
        }
        let mut answer = String::new();
        client.read_to_string(&mut answer).await.unwrap();
        let status = if path == "/unknown" { "404" } else { "413" };
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {status} ")),
            "{answer}"
        );
    }
}

/// Whoever isn't told that the connection ends can send the next request on
/// it, and gets no answer.
#[tokio::test]
async fn a_refusal_says_whether_its_connection_ends() {
    use tokio::io::AsyncReadExt;

    let h = Harness::provider_key(ok()).await;
    let head = "POST /unknown HTTP/1.1\r\nhost: localhost\r\ncontent-length: 2\r\n";
    let whole = format!("{head}\r\n{{}}{head}connection: close\r\n\r\n{{}}");
    let without_its_body = format!("{head}\r\n");
    for (sent, answers) in [(whole, 2), (without_its_body, 1)] {
        let mut client = h.raw(sent.as_bytes()).await;
        let mut read = String::new();
        client.read_to_string(&mut read).await.unwrap();
        assert_eq!(read.matches("HTTP/1.1 404 ").count(), answers, "{read}");
        assert_eq!(read.matches("connection: close\r\n").count(), 1, "{read}");
    }
}

/// curl waits for a 100 before it uploads a large body.
#[tokio::test]
async fn a_body_with_a_length_over_the_limit_is_refused_before_it_is_sent() {
    let h = Harness::provider_key(ok()).await;
    let head = "POST /v1/messages HTTP/1.1\r\nhost: localhost\r\ncontent-length: 2048\r\n\
                expect: 100-continue\r\n\r\n";
    let mut client = h.raw(head.as_bytes()).await;
    let mut status = [0; 12];
    let answer = tokio::io::AsyncReadExt::read_exact(&mut client, &mut status);
    tokio::time::timeout(WAIT, answer).await.unwrap().unwrap();
    assert_eq!(&status, b"HTTP/1.1 413");
}

#[tokio::test]
async fn a_body_without_a_length_is_refused_when_it_passes_the_limit() {
    let (handler, mut bodies) = recording(|seen| seen.body);
    let h = Harness::provider_key(handler).await;
    // The harness allows 1024 bytes; the second chunk passes it mid-upload.
    let rest = vec![b' '; 1100];
    let res = h
        .send_chunked(messages(), &[br#"{"messages":["#, &rest])
        .await;
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(
        read_body(res)
            .await
            .starts_with(br#"{"type":"error","error":{"type":"request_too_large""#)
    );
    assert_quiet(&mut bodies, "the upstream got the body whole").await;
}

#[tokio::test]
async fn local_endpoints_and_unknown_paths() {
    let h = Harness::provider_key(ok()).await;
    assert_eq!(
        h.send(Request::head("/api/hello"), "").await.status(),
        StatusCode::OK
    );
    for request in [Request::get, Request::head] {
        for path in ["/healthz", "/readyz"] {
            assert_eq!(h.send(request(path), "").await.status(), StatusCode::OK);
        }
    }
    // A path that no API has gets Anthropic's error shape, also one that
    // leads out of the provider's address.
    for path in ["/", "/v2/messages", "/v1/../messages", "/v1/files/%2E%2e/x"] {
        let res = h.send(Request::post(path), "{}").await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
        let body = read_body(res).await;
        let expected =
            br#"{"type":"error","error":{"type":"not_found_error","message":"unsupported"#;
        assert!(body.starts_with(expected), "{path}: {body:?}");
    }
    // An endpoint without a route gets its own API's shape, naming the entry
    // that would serve it.
    for path in ["/v1/chat/completions", "/v1/files"] {
        let res = h.send(Request::post(path), "{}").await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
        let body = String::from_utf8(read_body(res).await.to_vec()).unwrap();
        assert!(body.starts_with(r#"{"error":{"#), "{body}");
        assert!(
            body.contains(
                "no upstream serves the OpenAI API: add an [[upstreams]] entry with \
                 provider = \\\"openai\\\""
            ),
            "{body}"
        );
    }
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 0);
}

/// `base_url` alone decides the version a provider gets: a client may send
/// none, one, or two.
#[tokio::test]
async fn the_provider_gets_its_own_address_however_the_client_spelled_the_path() {
    for (provider, base, endpoint, expected) in [
        ("anthropic", "", "/messages", "/v1/messages"),
        (
            "bedrock",
            "/anthropic",
            "/messages",
            "/anthropic/v1/messages",
        ),
        ("openai", "/v1", "/responses", "/v1/responses"),
        (
            "openai",
            "/api/paas/v4",
            "/chat/completions",
            "/api/paas/v4/chat/completions",
        ),
        ("openai", "", "/chat/completions", "/chat/completions"),
    ] {
        let (handler, mut seen) = recording(|seen| seen.uri.to_string());
        let write = |addr| {
            let entry = format!(
                "[[upstreams]]\nprovider = \"{provider}\"\nbase_url = \"http://{addr}{base}\"\n\
                 provider_key = {{ env = \"UNUSED\" }}\n"
            );
            config("", &entry)
        };
        let h = Harness::configured(handler, write, keyed_resources()).await;
        for version in ["", "/v1", "/v1/v1"] {
            for query in ["", "?beta=true"] {
                let sent = format!("{version}{endpoint}{query}");
                let res = h.send(Request::post(&sent), r#"{"model":"m"}"#).await;
                assert_eq!(res.status(), StatusCode::OK);
                read_body(res).await;
                assert_eq!(
                    seen.recv().await.unwrap(),
                    format!("{expected}{query}"),
                    "{sent}"
                );
                assert_eq!(h.usage_record().await["endpoint"], format!("/v1{endpoint}"));
            }
        }
    }
}

/// A request may name another server in its first line. With a token it goes
/// to the provider all the same, so Wye is no open proxy and nobody else gets
/// the provider's key. Without `[auth]` it's refused, as a web page's is.
#[tokio::test]
async fn a_request_for_another_server_never_reaches_it() {
    let head = format!(
        "POST http://elsewhere.example/v1/messages HTTP/1.1\r\n\
         host: elsewhere.example\r\nauthorization: Bearer {}\r\n\
         connection: close\r\ncontent-length: 2\r\n\r\n{{}}",
        token("alice")
    );
    let answer = async |h: &Harness| {
        let mut answer = String::new();
        let mut client = h.raw(head.as_bytes()).await;
        tokio::io::AsyncReadExt::read_to_string(&mut client, &mut answer)
            .await
            .unwrap();
        answer
    };

    let (h, mut seen) = Harness::recorded(|seen| seen, &auth_section("")).await;
    let allowed = answer(&h).await;
    assert!(allowed.starts_with("HTTP/1.1 200 OK\r\n"), "{allowed}");
    let sent = seen.recv().await.unwrap();
    assert_eq!(sent.uri, "/v1/messages");
    assert_ne!(sent.headers["host"], "elsewhere.example");
    assert_eq!(sent.headers["x-api-key"], PROVIDER_KEY);

    let (h, mut seen) = Harness::recorded(|seen| seen, "").await;
    let refused = answer(&h).await;
    assert!(
        refused.starts_with("HTTP/1.1 403 Forbidden\r\n"),
        "{refused}"
    );
    assert!(seen.try_recv().is_err());
}

/// Following a redirect would take the provider's key to a server that the
/// config doesn't name, so the client gets it as it is.
#[tokio::test]
async fn a_redirect_goes_back_to_the_client() {
    let (elsewhere, reached) = spawn_counted(ok()).await;
    let location = format!("http://{elsewhere}/v1/messages");
    let sent = location.clone();
    let redirect = answering(move || {
        let mut res = full(StatusCode::TEMPORARY_REDIRECT, "");
        res.headers_mut().insert("location", sent.parse().unwrap());
        res
    });
    let h = Harness::provider_key(redirect).await;
    let res = h.send(messages(), "{}").await;
    assert_eq!(res.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(res.headers()["location"], location);
    read_body(res).await;
    assert_eq!(reached.load(Ordering::Relaxed), 0);
}

/// A provider on this machine without a key gets none, and not what the
/// caller sent either: with `[auth]` that is a gateway token.
#[tokio::test]
async fn a_provider_without_a_key_gets_no_credential() {
    let (handler, mut rx) = recording(|seen| seen.headers);
    let (addr, hits) = spawn_counted(handler).await;
    let text = config(
        "",
        &format!("[[upstreams]]\nprovider = \"openai\"\nbase_url = \"http://{addr}/v1\"\n"),
    );
    let parsed = Config::from_toml_str(&text).unwrap();
    let resources = Resources::resolve(&parsed, std::path::Path::new("."), None, None).unwrap();
    let h = Harness::launch_config(&text, resources, hits).await;
    const NOT_SENT: [&str; 5] = [
        "authorization",
        "x-api-key",
        "anthropic-workspace-id",
        "openai-organization",
        "openai-project",
    ];
    let mut req = Request::post("/v1/chat/completions").header("x-session-id", "s-1");
    for name in NOT_SENT {
        req = req.header(name, "callers-own");
    }
    let res = h.send(req, r#"{"model":"qwen3-coder"}"#).await;
    assert_eq!(res.status(), StatusCode::OK);
    read_body(res).await;
    let headers = rx.recv().await.unwrap();
    for name in NOT_SENT {
        assert!(headers.get(name).is_none(), "{name}");
    }
    assert_eq!(headers["x-session-id"], "s-1");
}

#[tokio::test]
async fn count_tokens_is_forwarded() {
    let h = Harness::provider_key(Arc::new(|seen: Seen| {
        Box::pin(async move {
            assert_eq!(seen.uri.path(), "/v1/messages/count_tokens");
            full(StatusCode::OK, r#"{"input_tokens":3}"#)
        })
    }))
    .await;
    let res = h
        .send(Request::post("/v1/messages/count_tokens"), "{}")
        .await;
    assert_eq!(read_body(res).await, r#"{"input_tokens":3}"#);
}

#[tokio::test]
async fn large_headers_fit_the_connection_buffer_and_oversized_ones_are_rejected() {
    let h = Harness::provider_key(ok()).await;
    // An 8 KiB gateway token plus other headers fits the connection buffer.
    let credential = "x".repeat(8 * 1024);
    let res = h
        .send(
            messages()
                .header("authorization", format!("Bearer {credential}"))
                .header("x-claude-code-extra", "y".repeat(4 * 1024)),
            "{}",
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);

    // Headers beyond the buffer bound are refused without reaching the upstream.
    let hits = h.upstream_hits.load(Ordering::Relaxed);
    let res = h
        .send(
            messages().header("x-oversized", "z".repeat(64 * 1024)),
            "{}",
        )
        .await;
    assert_eq!(res.status(), StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE);
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), hits);
}

#[tokio::test]
async fn a_provider_key_from_a_file_is_read_relative_to_the_config_and_trimmed() {
    let dir = TempDir::new("key");
    std::fs::create_dir_all(dir.join("secrets")).unwrap();
    std::fs::write(dir.join("secrets/provider-key"), "sk-from-file\n").unwrap();
    let (handler, mut rx) = recording(|seen| seen.headers);
    let (addr, hits) = spawn_counted(handler).await;
    let text = config(
        "",
        &format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://{addr}\"\n\
             provider_key = {{ file = \"secrets/provider-key\" }}\n"
        ),
    );
    let resources =
        Resources::resolve(&Config::from_toml_str(&text).unwrap(), &dir, None, None).unwrap();
    let h = Harness::launch_config(&text, resources, hits).await;
    let res = h.send(messages(), "{}").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap()["x-api-key"], "sk-from-file");

    std::fs::write(dir.join("secrets/provider-key"), " \n").unwrap();
    let err = Resources::resolve(&h.config, &dir, None, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("file is empty"), "{err}");
}
