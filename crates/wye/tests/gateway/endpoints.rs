//! The endpoints besides messages, responses, and chat: those whose tokens
//! Wye counts, and the ones it doesn't know, which it passes on unread.

use super::harness::*;

/// An OpenAI upstream entry's lines, then `sections`.
fn openai(sections: &str) -> String {
    format!("provider = \"openai\"\n{sections}")
}

/// A form with a file in it, `len` bytes of it.
fn form(len: usize) -> (http::request::Builder, Vec<u8>) {
    let head = "--x\r\ncontent-disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\n\r\n";
    let body = [head.as_bytes(), &vec![0xff; len], b"\r\n--x--\r\n"].concat();
    let req = Request::post("/").header("content-type", "multipart/form-data; boundary=x");
    (req, body)
}

/// The refusal of `req` in a few words: its status, and its message.
async fn refused(h: &Harness, req: http::request::Builder, body: &[u8]) -> (u16, String) {
    let res = h.send(req, body.to_vec()).await;
    let (status, _, message) = refusal(res).await.unwrap();
    (status, message)
}

/// Whatever Wye doesn't know goes to the provider and back as it is, over
/// both versions of HTTP. A request without a body gets none on the way.
#[tokio::test]
async fn an_endpoint_that_wye_does_not_know_is_passed_on() {
    let ca = TestCa::generate();
    for http2 in [false, true] {
        let answer = || full(StatusCode::OK, "a file");
        let (handler, mut seen) = recording_reply(|seen| seen, answer);
        let h = if http2 {
            Harness::start_tls_with(handler, &ca, true, None, &openai("")).await
        } else {
            Harness::keyed(handler, &openai("")).await
        };
        // Four times what the harness allows a body that is read.
        let (upload, file) = form(4096);
        for (req, to, body) in [
            (Request::get("/v1/models"), "/v1/models", vec![]),
            (
                Request::get("/models?limit=2"),
                "/v1/models?limit=2",
                vec![],
            ),
            (
                Request::get("/v1/files/file-1/content"),
                "/v1/files/file-1/content",
                vec![],
            ),
            (
                Request::delete("/v1/files/file-1"),
                "/v1/files/file-1",
                vec![],
            ),
            (
                Request::post("/v1/batches"),
                "/v1/batches",
                br#"{"input_file_id":"file-1"}"#.to_vec(),
            ),
            (upload.uri("/v1/files"), "/v1/files", file),
        ] {
            let method = req.method_ref().unwrap().clone();
            let res = h.send(req, body.clone()).await;
            assert_eq!(res.status(), StatusCode::OK, "{method} {to}");
            assert_eq!(read_body(res).await, "a file");
            let got = seen.try_recv().unwrap();
            assert_eq!(got.version == Version::HTTP_2, http2);
            assert_eq!(got.method, method);
            assert_eq!(got.uri.path_and_query().unwrap(), to);
            assert_eq!(got.body, body, "{method} {to}");
            assert_eq!(got.headers["x-api-key"], PROVIDER_KEY);
            let length = got.headers.get("content-length");
            let length = length.map(|v| v.to_str().unwrap().to_owned());
            let sent = (!body.is_empty()).then(|| body.len().to_string());
            assert_eq!(length, sent, "{method} {to}");
            assert!(!got.headers.contains_key("transfer-encoding"), "{to}");

            // Its path can have an id in it, so the record leaves it out.
            let record = h.usage_record().await;
            assert_eq!(record["endpoint"], "/v1/*");
            assert_eq!(record["status"], 200);
            assert_eq!(record["outcome"], "completed");
            assert_eq!(record["usage_status"], "none");
            assert_eq!(record["upstream"], "openai");
        }
    }
}

/// Files and models are at the same path in both APIs.
#[tokio::test]
async fn the_api_a_request_speaks_decides_where_it_goes() {
    let (anthropic, mut at_anthropic) = recording(|seen| seen.uri.path().to_owned());
    let (ours, mut at_openai) = recording(|seen| seen.uri.path().to_owned());
    let entries = upstream(spawn_counted(anthropic).await.0, "")
        + &upstream(spawn_counted(ours).await.0, "provider = \"openai\"");
    let key = || UpstreamResources::new(UpstreamAuth::api_key(PROVIDER_KEY).unwrap());
    let resources = with_upstreams(vec![key(), key()]);
    let h = Harness::launch_config(&config("", &entries), resources, Arc::default()).await;
    for path in ["/v1/files", "/v1/models"] {
        let speaks = Request::get(path).header("anthropic-version", "2023-06-01");
        assert_eq!(h.send(speaks, "").await.status(), StatusCode::OK);
        assert_eq!(at_anthropic.try_recv().unwrap(), path);
        let res = h.send(Request::get(path), "").await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(at_openai.try_recv().unwrap(), path);
    }
    let batches = "/v1/messages/batches";
    h.send(Request::get(batches), "").await;
    assert_eq!(at_anthropic.try_recv().unwrap(), batches);
}

/// What one request stores, the next one looks for, whatever its session.
#[tokio::test]
async fn an_endpoint_that_wye_does_not_know_has_one_upstream() {
    let (first, mut at_first) = recording(|seen| seen.uri.path().to_owned());
    let (second, mut at_second) = recording(|seen| seen.uri.path().to_owned());
    let entries = upstream(spawn_counted(first).await.0, &openai("id = \"first\""))
        + &upstream(spawn_counted(second).await.0, &openai("id = \"second\""));
    let key = || UpstreamResources::new(UpstreamAuth::api_key(PROVIDER_KEY).unwrap());
    let resources = with_upstreams(vec![key(), key()]);
    let h = Harness::launch_config(&config("", &entries), resources, Arc::default()).await;
    let ask = |method, path: &'static str, session: usize| {
        let req = Request::builder().method(method).uri(path);
        h.send(
            req.header("x-session-id", format!("session-{session}")),
            "{}",
        )
    };
    for session in 0..8 {
        ask(Method::DELETE, "/v1/files/file-1", session).await;
        assert_eq!(at_first.try_recv().unwrap(), "/v1/files/file-1");
    }
    // Sessions are shared out between the two for an endpoint that Wye knows.
    for session in 0..8 {
        ask(Method::POST, "/v1/embeddings", session).await;
    }
    assert_eq!(at_first.try_recv().unwrap(), "/v1/embeddings");
    assert_eq!(at_second.try_recv().unwrap(), "/v1/embeddings");
}

/// The callers of a gateway with tokens share an account: none of them may
/// read or delete what another one keeps there.
#[tokio::test]
async fn a_shared_gateway_keeps_its_callers_out_of_the_account() {
    let h = Harness::keyed(ok(), &openai(&auth_section(""))).await;
    let alice = |req: http::request::Builder| req.header("authorization", "Bearer wye_alice");
    for req in [
        Request::get("/v1/files"),
        Request::delete("/v1/files/file-1"),
        Request::get("/v1/responses/resp_1"),
        Request::post("/v1/responses/resp_1/cancel"),
        Request::get("/v1/models"),
        Request::get("/v1/embeddings"),
        Request::post("/v1/embeddings/"),
        Request::post("/v1/%65mbeddings"),
    ] {
        let (status, message) = refused(&h, alice(req), b"").await;
        assert_eq!(status, 404);
        assert!(message.contains("share an account"), "{message}");
    }
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 0);

    let res = h.send(alice(Request::post("/v1/embeddings")), "{}").await;
    assert_eq!(res.status(), StatusCode::OK);
    read_body(res).await;
    // The first record is this one's: nothing else reached a provider.
    assert_eq!(h.usage_record().await["endpoint"], "/v1/embeddings");

    // Without a good token the answer doesn't say what the gateway knows.
    let (status, _) = refused(&h, Request::get("/v1/files"), b"").await;
    assert_eq!(status, 401);
    let record = h.usage_record().await;
    assert_eq!(record["endpoint"], "/v1/*");
    assert_eq!(record["outcome"], "refused");
}

#[tokio::test]
async fn embeddings_have_a_cost() {
    const VECTOR: &str = r#"{"object":"list","data":[{"object":"embedding","index":0,"embedding":[0.5]}],"model":"text-embedding-3-small","usage":{"prompt_tokens":3000,"total_tokens":3000}}"#;
    let answer = || json(full(StatusCode::OK, VECTOR));
    let h = Harness::keyed(answering(answer), &openai("")).await;
    let body = r#"{"model":"text-embedding-3-small","input":["a"]}"#;
    let res = h.send(Request::post("/v1/embeddings"), body).await;
    assert_eq!(read_body(res).await, VECTOR);
    let record = h.usage_record().await;
    assert_eq!(record["endpoint"], "/v1/embeddings");
    assert_eq!(record["model"], "text-embedding-3-small");
    assert_eq!(record["usage_status"], "complete");
    assert_eq!(record["input_tokens"], 3000);
    assert_eq!(record["output_tokens"], 0);
    // $0.02 per million tokens.
    assert_eq!(record["cost_usd"], "0.00006");
    assert_eq!(record["cost_status"], "complete");
}

/// A sound costs something and doesn't say how much.
#[tokio::test]
async fn an_answer_that_counts_nothing_has_an_unknown_cost() {
    let answer = || {
        let mut res = full(StatusCode::OK, &b"ID3\x04\x00"[..]);
        let sound = http::HeaderValue::from_static("audio/mpeg");
        res.headers_mut().insert("content-type", sound);
        res
    };
    let h = Harness::keyed(answering(answer), &openai("")).await;
    let body = r#"{"model":"tts-1","input":"hi","voice":"alloy"}"#;
    let res = h.send(Request::post("/v1/audio/speech"), body).await;
    assert_eq!(res.headers()["content-type"], "audio/mpeg");
    assert_eq!(read_body(res).await, &b"ID3\x04\x00"[..]);
    let record = h.usage_record().await;
    assert_eq!(record["endpoint"], "/v1/audio/speech");
    assert_eq!(record["usage_status"], "unknown");
    assert_eq!(record["cost_status"], "unknown");
}

/// Wye can't read the model in a form. It lets one through unread, also with
/// an alias to look for, but not past a list of models.
#[tokio::test]
async fn a_form_is_passed_on_unread_or_not_at_all() {
    let alias = "\n[[aliases]]\nname = \"ears\"\nmodel = \"gpt-4o-transcribe\"\n";
    let any = format!("{}{alias}", auth_section(""));
    let some = format!("{}{alias}", auth_section("models = [\"gpt-*\"]"));
    for (sections, passes) in [(alias, true), (&any, true), (&some, false)] {
        let (h, mut bodies) = Harness::recorded(|seen| seen.body, &openai(sections)).await;
        let (req, body) = form(100);
        let req = req
            .uri("/v1/audio/transcriptions")
            .header("authorization", "Bearer wye_alice");
        if passes {
            assert_eq!(h.send(req, body.clone()).await.status(), StatusCode::OK);
            assert_eq!(bodies.try_recv().unwrap(), body);
        } else {
            let (status, message) = refused(&h, req, &body).await;
            assert_eq!(status, 403);
            assert!(message.contains("a form"), "{message}");
            assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 0);
        }
    }
}

/// Not every request has to name a model. One that is checked for it does.
#[tokio::test]
async fn a_request_without_a_model_goes_on_unless_the_model_is_checked() {
    let body = r#"{"prompt":"a cat"}"#;
    let ask = || Request::post("/v1/images/generations").header("x-api-key", "wye_alice");
    let alias = "\n[[aliases]]\nname = \"painter\"\nmodel = \"gpt-image-2\"\n";
    let ceiling = auth_section("max_output_tokens = 10");
    for sections in [alias, &ceiling] {
        let (h, mut bodies) = Harness::recorded(|seen| seen.body, &openai(sections)).await;
        assert_eq!(h.send(ask(), body).await.status(), StatusCode::OK);
        assert_eq!(bodies.try_recv().unwrap(), body);
    }
    let permissions = openai(&auth_section("models = [\"gpt-*\"]"));
    let h = Harness::keyed(ok(), &permissions).await;
    let (status, message) = refused(&h, ask(), body.as_bytes()).await;
    assert_eq!((status, &*message), (400, "request has no model"));
}

/// Codex and OpenCode ask for a WebSocket first. A `426` sends them on to
/// ordinary requests.
#[tokio::test]
async fn a_websocket_is_answered_with_what_wye_speaks() {
    use tokio::io::AsyncReadExt;

    let h = Harness::keyed(ok(), &openai("")).await;
    let ask = async |line: &str| {
        let head = format!(
            "{line} HTTP/1.1\r\nhost: localhost\r\nsec-websocket-version: 13\r\n\
             sec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\nconnection: "
        );
        let upgrade = |to: &str| format!("{head}upgrade, close\r\nupgrade: {to}\r\n\r\n");
        let mut answers = Vec::new();
        for to in ["websocket", "h2c"] {
            let mut client = h.raw(upgrade(to).as_bytes()).await;
            let mut answer = String::new();
            let read = client.read_to_string(&mut answer);
            tokio::time::timeout(WAIT, read).await.unwrap().unwrap();
            answers.push(answer.to_ascii_lowercase());
        }
        answers
    };
    let answers = ask("GET /v1/responses").await;
    let refusal = &answers[0];
    assert!(refusal.starts_with("http/1.1 426 "), "{refusal}");
    assert!(refusal.contains("\r\nupgrade: http/1.1\r\n"), "{refusal}");
    assert!(refusal.contains("no websockets"), "{refusal}");
    // Java's own client asks for HTTP/2 along with an ordinary request.
    let ordinary = &answers[1];
    assert!(ordinary.starts_with("http/1.1 200 "), "{ordinary}");
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 1);
}

/// The answer to a `TRACE` is the request as the provider got it, with the
/// provider key.
#[tokio::test]
async fn a_trace_is_not_passed_on() {
    let h = Harness::keyed(ok(), &openai("")).await;
    let trace = Request::builder()
        .method(Method::TRACE)
        .uri("/v1/responses");
    let (status, message) = refused(&h, trace, b"").await;
    assert_eq!((status, &*message), (404, "unsupported endpoint"));
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 0);
}

/// The config's list of models comes before the provider's. Codex asks for
/// one in a format of its own, which only the provider can have.
#[tokio::test]
async fn the_configs_models_come_before_the_providers() {
    let list = "\n[discovery]\nmodels = [{ id = \"gpt-5.5\" }]\n";
    for (sections, path, theirs) in [
        ("", "/v1/models", true),
        ("", "/v1/models?client_version=1.0.0", true),
        (list, "/v1/models", false),
        (list, "/v1/models?client_version=1.0.0", true),
        (list, "/v1/models/gpt-5.5", true),
    ] {
        let h = Harness::keyed(ok(), &openai(sections)).await;
        let body = read_body(h.send(Request::get(path), "").await).await;
        assert_eq!(body == "{}", theirs, "{path} with {sections:?}: {body:?}");
        let hits = h.upstream_hits.load(Ordering::Relaxed);
        assert_eq!(hits, usize::from(theirs), "{path} with {sections:?}");
    }
}

/// `wye run` asks whether its token is a good one, and the answer comes from
/// the gateway alone.
#[tokio::test]
async fn the_health_check_tells_a_bad_token() {
    let shared = Harness::keyed(ok(), &auth_section("")).await;
    let own = Harness::keyed(ok(), "").await;
    for (h, name, status) in [
        (&shared, Some("alice"), 200),
        (&shared, Some("mallory"), 401),
        (&shared, None, 200),
        (&own, Some("mallory"), 200),
    ] {
        let mut req = Request::get("/healthz");
        if let Some(name) = name {
            req = req.header("authorization", format!("Bearer {}", token(name)));
        }
        assert_eq!(h.send(req, "").await.status().as_u16(), status, "{name:?}");
        assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 0);
    }
}
