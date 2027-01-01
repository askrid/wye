//! Gateway tokens end to end.

use super::harness::*;

/// Gateway with a token for `alice`, recording what the upstream receives.
async fn harness() -> (Harness, mpsc::Receiver<HeaderMap>) {
    Harness::recorded(|seen| seen.headers, &auth_section("")).await
}

#[tokio::test]
async fn valid_token_is_replaced_by_the_provider_key() {
    let (h, mut seen) = harness().await;
    let t = token("alice");

    let res = h.send(bearer(&t), "{}").await;
    assert_eq!(res.status(), StatusCode::OK);
    let headers = seen.recv().await.unwrap();
    assert_eq!(headers["x-api-key"], PROVIDER_KEY);
    assert!(headers.get("authorization").is_none());
    let record = h.usage_record().await;
    assert_eq!(record["subject"], "alice");

    // Claude Code's ANTHROPIC_API_KEY sends the token as x-api-key.
    let res = h.send(messages().header("x-api-key", &t), "{}").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(seen.recv().await.unwrap()["x-api-key"], PROVIDER_KEY);
}

#[tokio::test]
async fn missing_or_foreign_tokens_never_reach_upstream() {
    let (h, _seen) = harness().await;
    let alice = token("alice");
    for header in [
        None,
        Some(format!("Bearer {}", token("mallory"))),
        // What the config has is no token.
        Some(format!("Bearer {}", gateway_core::token::hash(&alice))),
        Some("Bearer alice".to_owned()),
        Some(format!("Basic {alice}")),
    ] {
        let req = match &header {
            Some(value) => messages().header("authorization", value),
            None => messages(),
        };
        let res = h.send(req, "{}").await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{header:?}");
        assert!(
            read_body(res)
                .await
                .starts_with(br#"{"type":"error","error":{"type":"authentication_error""#)
        );
    }
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 0);
    // Probes stay open without a token.
    assert_eq!(
        h.send(Request::head("/api/hello"), "").await.status(),
        StatusCode::OK
    );
    assert_eq!(
        h.send(Request::get("/healthz"), "").await.status(),
        StatusCode::OK
    );
}

/// A gateway starts with an entry whose day is over, since it may have started
/// with it before.
#[tokio::test]
async fn a_token_ends_on_the_day_in_its_entry() {
    let others = entry("bob", "expires = 2026-12-31") + &entry("carol", "expires = 9999-12-31");
    let (h, _seen) = Harness::recorded(|seen| seen.headers, &auth_section(&others)).await;
    for (name, status) in [
        ("alice", StatusCode::OK),
        ("bob", StatusCode::UNAUTHORIZED),
        ("carol", StatusCode::OK),
    ] {
        let res = h.send(bearer(&token(name)), "{}").await;
        assert_eq!(res.status(), status, "{name}");
    }
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 2);
}

/// Gateway with these lines in `[auth]`, a token for `alice`, and one for `bob`
/// that is only for Haiku, recording the request bodies the upstream receives.
async fn body_harness(auth: &str) -> (Harness, mpsc::Receiver<Bytes>) {
    let bob = entry("bob", "models = [\"claude-haiku-*\"]");
    Harness::recorded(|seen| seen.body, &auth_section(&format!("{auth}\n{bob}"))).await
}

const HAIKU: &str =
    r#"{"model":"claude-haiku-4-5","max_tokens":1,"messages":[{"role":"user","content":"hi"}]}"#;
const SONNET: &str = r#"{"model":"claude-sonnet-4-5","max_tokens":1,"messages":[]}"#;

#[tokio::test]
async fn a_body_wye_cannot_read_as_utf8_json_is_refused_under_a_policy() {
    let (h, _bodies) = body_harness("").await;
    let t = token("bob");
    // Every line counts: a provider may honour the second.
    let with_lines = |name: &'static str, values: &[&'static str]| {
        let mut req = bearer(&t);
        let headers = req.headers_mut().unwrap();
        headers.remove(name);
        for value in values {
            headers.append(name, http::HeaderValue::from_static(value));
        }
        req
    };
    let with = |name: &'static str, value: &'static str| with_lines(name, &[value]);
    for (name, values) in [
        ("content-encoding", &["br"][..]),
        ("content-encoding", &["identity", "br"]),
        ("content-encoding", &["identity, br"]),
        ("content-type", &["application/json; charset=utf-16"]),
        (
            "content-type",
            &["application/json", "application/json; charset=utf-7"],
        ),
        (
            "content-type",
            &["application/json; charset=utf-8; charset=utf-7"],
        ),
    ] {
        let res = h.send(with_lines(name, values), HAIKU).await;
        assert_eq!(
            res.status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "{name}: {values:?}"
        );
    }
    // A value that cannot be read could hide a charset.
    let mut opaque = with("content-type", "application/json");
    opaque.headers_mut().unwrap().insert(
        "content-type",
        http::HeaderValue::from_bytes(b"application/json; charset=utf-7; x=\xff").unwrap(),
    );
    let res = h.send(opaque, HAIKU).await;
    assert_eq!(res.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let utf8 = with("content-type", "application/json; charset=UTF-8");
    assert_eq!(h.send(utf8, HAIKU).await.status(), StatusCode::OK);
    assert_eq!(h.upstream_hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn token_models_allow_or_refuse_before_upstream() {
    let (h, mut bodies) = body_harness("").await;
    let t = token("bob");
    let req = || bearer(&t);

    let res = h.send(req(), HAIKU).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(bodies.recv().await.unwrap(), HAIKU, "forwarded unchanged");
    h.usage_record().await;

    let res = h.send(req(), SONNET).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let refusal = read_body(res).await;
    assert!(refusal.starts_with(br#"{"type":"error","error":{"type":"permission_error""#));
    // The refusal names the model, so the client knows what to change.
    let refusal = String::from_utf8(refusal.to_vec()).unwrap();
    assert!(refusal.contains("claude-sonnet"), "{refusal}");
    assert_eq!(h.upstream_hits.load(Ordering::SeqCst), 1);
    assert_eq!(h.usage_record().await["status"], 403);

    for (body, status) in [
        (r#"{"max_tokens":1}"#, StatusCode::BAD_REQUEST),
        (
            r#"{"model":"claude-haiku-4-5","model":"claude-opus-4-1"}"#,
            StatusCode::BAD_REQUEST,
        ),
        ("not json", StatusCode::BAD_REQUEST),
    ] {
        let res = h.send(req(), body).await;
        assert_eq!(res.status(), status, "{body}");
        h.usage_record().await;
    }
    assert_eq!(h.upstream_hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn configured_models_are_a_ceiling_tokens_cannot_widen() {
    let carol = entry("carol", "models = [\"*\"]");
    let (h, mut bodies) = body_harness(&format!("models = [\"claude-haiku-*\"]\n{carol}")).await;
    for t in [token("alice"), token("carol")] {
        let req = || bearer(&t);
        assert_eq!(h.send(req(), HAIKU).await.status(), StatusCode::OK);
        assert_eq!(bodies.recv().await.unwrap(), HAIKU);
        assert_eq!(h.send(req(), SONNET).await.status(), StatusCode::FORBIDDEN);
    }
}

#[tokio::test]
async fn tokens_without_any_model_list_skip_the_check() {
    let (h, mut bodies) = body_harness("").await;
    let t = token("alice");
    // Not even JSON: without a restriction, Wye does not read the body.
    let res = h.send(bearer(&t), "not json").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(bodies.recv().await.unwrap(), "not json");
}

#[tokio::test]
async fn max_tokens_above_the_stricter_limit_is_refused() {
    let carol = entry("carol", "max_output_tokens = 4000");
    let (h, mut bodies) = body_harness(&format!("max_output_tokens = 8000\n{carol}")).await;
    let t = token("carol");
    let req = || bearer(&t);
    let within = r#"{"model":"claude-haiku-4-5","max_tokens":4000,"messages":[]}"#;
    assert_eq!(h.send(req(), within).await.status(), StatusCode::OK);
    assert_eq!(bodies.recv().await.unwrap(), within);
    h.usage_record().await;

    // The token's 4000 is stricter than the configured 8000.
    let res = h
        .send(
            req(),
            r#"{"model":"claude-haiku-4-5","max_tokens":6000,"messages":[]}"#,
        )
        .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let text = read_body(res).await;
    assert!(
        String::from_utf8_lossy(&text)
            .contains("max_tokens 6000 exceeds the output-token ceiling of 4000"),
        "{text:?}"
    );
    assert_eq!(h.upstream_hits.load(Ordering::SeqCst), 1);
    h.usage_record().await;

    // count_tokens generates nothing; the ceiling does not apply.
    let count =
        Request::post("/v1/messages/count_tokens").header("authorization", format!("Bearer {t}"));
    let res = h
        .send(
            count,
            r#"{"model":"claude-haiku-4-5","max_tokens":999999,"messages":[]}"#,
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_late_max_tokens_above_the_limit_aborts_the_upstream_request() {
    let (h, mut bodies) = body_harness("max_output_tokens = 4000").await;
    late_max_tokens_is_refused(&h, &mut bodies).await;
}

#[tokio::test]
async fn a_late_refusal_gets_the_same_answer_from_an_http2_upstream() {
    // hyper's HTTP/2 client drops the request body's error and resets the
    // stream; the refusal must still reach the client.
    let ca = TestCa::generate();
    let (handler, mut bodies) = recording(|seen| seen.body);
    let auth = auth_section("max_output_tokens = 4000");
    let h = Harness::start_tls_with(handler, &ca, true, None, &auth).await;
    late_max_tokens_is_refused(&h, &mut bodies).await;
}

#[tokio::test]
async fn a_late_second_model_aborts_the_upstream_request() {
    let (h, mut bodies) = body_harness("").await;
    let req = bearer(&token("bob"));
    let chunks: [&[u8]; 2] = [
        br#"{"model":"claude-haiku-4-5","messages":[],"#,
        br#""model":"claude-opus-5-5"}"#,
    ];
    let res = h.send_chunked(req, &chunks).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let text = read_body(res).await;
    assert!(
        String::from_utf8_lossy(&text).contains("request names model more than once"),
        "{text:?}"
    );
    assert_quiet(&mut bodies, "the upstream received a complete body").await;
}

/// The client streams the body, model first and max_tokens in a later
/// chunk; the gateway refuses it and the upstream never sees it complete.
async fn late_max_tokens_is_refused(h: &Harness, bodies: &mut mpsc::Receiver<Bytes>) {
    let req = bearer(&token("alice"));
    let chunks: [&[u8]; 2] = [
        br#"{"model":"claude-haiku-4-5","messages":[],"#,
        br#""max_tokens":9000}"#,
    ];
    let res = h.send_chunked(req, &chunks).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let text = read_body(res).await;
    assert!(
        String::from_utf8_lossy(&text).contains("max_tokens 9000"),
        "{text:?}"
    );
    assert_quiet(bodies, "the upstream received a complete body").await;
}

#[tokio::test]
async fn model_discovery_lists_only_permitted_models() {
    let (h, _bodies) = body_harness(
        "models = [\"claude-*\"]\n\
         [discovery]\nmodels = [{ id = \"claude-sonnet-4-6\", display_name = \"Sonnet\" }, \
         { id = \"claude-haiku-4-5\" }, { id = \"gpt-5\" }]",
    )
    .await;
    let list = |t: Option<String>| {
        let mut req = Request::get("/v1/models?limit=1000");
        if let Some(t) = t {
            req = req.header("x-api-key", t);
        }
        h.send(req, "")
    };
    let ids = |body: Bytes| -> Vec<String> {
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        json["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_owned())
            .collect()
    };

    let res = list(Some(token("alice"))).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "application/json");
    assert_eq!(
        ids(read_body(res).await),
        ["claude-sonnet-4-6", "claude-haiku-4-5"],
        "the configured ceiling drops gpt-5"
    );

    let res = list(Some(token("bob"))).await;
    assert_eq!(ids(read_body(res).await), ["claude-haiku-4-5"]);

    assert_eq!(list(None).await.status(), StatusCode::UNAUTHORIZED);
    for path in ["/models", "/v1/v1/models"] {
        let req = Request::get(path).header("x-api-key", token("alice"));
        assert_eq!(h.send(req, "").await.status(), StatusCode::OK, "{path}");
    }
    assert_eq!(h.upstream_hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn model_discovery_is_absent_without_a_catalog() {
    let (h, _bodies) = body_harness("").await;
    // A bad token still gets a 401, which `wye run` asks for.
    for (name, status) in [
        ("alice", StatusCode::NOT_FOUND),
        ("mallory", StatusCode::UNAUTHORIZED),
    ] {
        let req = Request::get("/v1/models").header("x-api-key", token(name));
        assert_eq!(h.send(req, "").await.status(), status, "{name}");
    }
}
