//! A route with several upstreams: the choice per session and per model, each
//! upstream's own provider key, and the upstream in usage records.

use super::harness::*;

/// An upstream that answers with its name and the `x-api-key` it received.
async fn named_upstream(name: &'static str, hits: &Arc<AtomicUsize>) -> SocketAddr {
    let handler: Handler = Arc::new(move |seen: Seen| {
        let key = seen.headers["x-api-key"].to_str().unwrap().to_owned();
        Box::pin(async move {
            let body = format!("{{\"upstream\":\"{name}\",\"key\":\"{key}\"}}");
            full(StatusCode::OK, body)
        })
    });
    spawn_upstream(handler, Arc::clone(hits), None, None).await
}

#[tokio::test]
async fn sessions_stick_to_one_upstream_with_its_own_key() {
    let hits = Arc::new(AtomicUsize::new(0));
    let a = named_upstream("team-a", &hits).await;
    let b = named_upstream("team-b", &hits).await;
    let upstreams = upstream(a, "id = \"team-a\"") + &upstream(b, "id = \"team-b\"");
    let resources = with_upstreams(vec![
        UpstreamResources::new(UpstreamAuth::api_key("key-team-a").unwrap()),
        UpstreamResources::new(UpstreamAuth::api_key("key-team-b").unwrap()),
    ]);
    let h = Harness::launch_config(&config("", &upstreams), resources, hits).await;
    let route = h.config.routes.anthropic.as_ref().unwrap();

    let mut used = [false; 2];
    for i in 0..16 {
        let session = format!("session-{i}");
        let ranking = route.rank(session.as_bytes(), None).unwrap();
        let expected = &*route.upstreams()[ranking.first()].id;
        // Twice per session: the same upstream both times.
        for _ in 0..2 {
            let mut req = messages();
            req.headers_mut()
                .unwrap()
                .insert("x-claude-code-session-id", session.parse().unwrap());
            let res = h.send(req, r#"{"model":"m","max_tokens":1}"#).await;
            assert_eq!(res.status(), StatusCode::OK);
            let body: serde_json::Value = serde_json::from_slice(&read_body(res).await).unwrap();
            assert_eq!(body["upstream"], expected, "{session}");
            assert_eq!(body["key"], format!("key-{expected}"));
            assert_eq!(h.usage_record().await["upstream"], expected);
        }
        used[usize::from(expected == "team-b")] = true;
    }
    assert_eq!(used, [true, true], "16 sessions all landed on one upstream");
}

/// A mock whose requests, their headers and bodies, arrive at the returned
/// channel.
async fn recorded() -> (SocketAddr, mpsc::Receiver<(HeaderMap, Bytes)>) {
    let (handler, rx) = recording(|seen| (seen.headers, seen.body));
    (spawn_counted(handler).await.0, rx)
}

/// A Claude login beside a server on this machine: a model goes to the
/// upstream that lists it, and the login only to Anthropic.
#[tokio::test]
async fn a_model_goes_to_the_upstream_that_lists_it_and_the_login_stays_with_its_own() {
    let (cloud, mut at_cloud) = recorded().await;
    let (local, mut at_local) = recorded().await;
    let entry = |addr: SocketAddr, lines: &str| {
        format!("[[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://{addr}\"\n{lines}\n")
    };
    let entries = entry(cloud, "id = \"cloud\"\nforward_caller_credential = true")
        + &entry(local, "id = \"local\"\nmodels = [\"qwen3*\"]")
        + "[[aliases]]\nname = \"cheap\"\nmodel = \"qwen3:0.6b\"\n";
    let resources = with_upstreams(vec![
        UpstreamResources::new(UpstreamAuth::ForwardCaller),
        UpstreamResources::new(UpstreamAuth::None),
    ]);
    let h = Harness::launch_config(&config("", &entries), resources, Arc::default()).await;
    let login = "Bearer sk-ant-oat-caller";
    let count = || messages().uri("/v1/messages/count_tokens");
    for (req, sent, received, upstream) in [
        // The model may come last: the body is held until it is read.
        (messages(), "claude-opus-5-6", "claude-opus-5-6", "cloud"),
        (messages(), "qwen3:0.6b", "qwen3:0.6b", "local"),
        (count(), "qwen3:0.6b", "qwen3:0.6b", "local"),
        (messages(), "cheap", "qwen3:0.6b", "local"),
        // No upstream lists it: the one without a list.
        (messages(), "qwen", "qwen", "cloud"),
    ] {
        let body = |model: &str| format!(r#"{{"messages":[],"max_tokens":1,"model":"{model}"}}"#);
        let res = h.send(req.header("authorization", login), body(sent)).await;
        assert_eq!(res.status(), StatusCode::OK, "{sent}");
        read_body(res).await;
        assert_eq!(h.usage_record().await["upstream"], upstream, "{sent}");
        let seen = match upstream {
            "cloud" => &mut at_cloud,
            _ => &mut at_local,
        };
        let (headers, got) = seen.try_recv().unwrap();
        assert_eq!(got, body(received));
        assert_eq!(headers["content-length"], got.len().to_string());
        let credential = headers.get("authorization").map(|v| v.to_str().unwrap());
        assert_eq!(credential, (upstream == "cloud").then_some(login), "{sent}");
    }
    assert!(at_cloud.try_recv().is_err() && at_local.try_recv().is_err());
}

/// On either API, a rejected request moves only to an upstream that serves
/// its model, and a model that none serves is refused.
#[tokio::test]
async fn only_the_upstreams_that_serve_a_model_get_its_requests() {
    let rejecting = || {
        let reply = || full(StatusCode::TOO_MANY_REQUESTS, "{}");
        recording_reply(|seen| seen.body, reply)
    };
    for (provider, path) in [
        ("anthropic", "/v1/messages"),
        ("openai", "/v1/chat/completions"),
        ("openai", "/v1/responses"),
    ] {
        let hits = Arc::new(AtomicUsize::new(0));
        let mut entries = String::new();
        for (id, lines) in [
            ("a", "models = [\"m*\"]"),
            ("b", "models = [\"x*\"]"),
            ("c", "models = [\"x*\", \"m1\"]\nstandby = true"),
        ] {
            let addr = spawn_upstream(rejecting().0, Arc::clone(&hits), None, None).await;
            let lines = format!("id = \"{id}\"\nprovider = \"{provider}\"\n{lines}");
            entries += &upstream(addr, &lines);
        }
        let key = || UpstreamResources::new(UpstreamAuth::api_key("key").unwrap());
        let resources = with_upstreams(vec![key(), key(), key()]);
        let h = Harness::launch_config(&config("", &entries), resources, Arc::clone(&hits)).await;
        for (model, tried) in [("m1", &["a", "c"][..]), ("m2", &["a"]), ("x1", &["b", "c"])] {
            let before = hits.load(Ordering::Relaxed);
            let req = Request::post(path);
            let res = h.send(req, format!(r#"{{"model":"{model}"}}"#)).await;
            assert_eq!(
                res.status(),
                StatusCode::TOO_MANY_REQUESTS,
                "{path} {model}"
            );
            read_body(res).await;
            assert_eq!(
                hits.load(Ordering::Relaxed) - before,
                tried.len(),
                "{model}"
            );
            let record = h.usage_record().await;
            assert_eq!(record["upstream"], *tried.last().unwrap(), "{model}");
        }
        let before = hits.load(Ordering::Relaxed);
        let res = h.send(Request::post(path), r#"{"model":"z"}"#).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        let body: serde_json::Value = serde_json::from_slice(&read_body(res).await).unwrap();
        assert_eq!(
            body["error"]["message"],
            "no upstream serves the model \"z\": add it to the models of an [[upstreams]] entry"
        );
        assert_eq!(hits.load(Ordering::Relaxed), before, "nobody got it");
        let record = h.usage_record().await;
        assert_eq!(record["status"], 404);
        assert!(record.get("upstream").is_none(), "{record}");
    }
}

#[tokio::test]
async fn claude_platform_on_aws_gets_a_bearer_key_and_the_workspace() {
    let (handler, mut rx) = recording(|seen| seen.headers);
    let h = Harness::single_route(
        handler,
        "",
        "id = \"aws\"\nprovider = \"claude-platform-aws\"\nworkspace_id = \"wrkspc_01AbCd\"",
        UpstreamAuth::bearer("aws-short-term-key").unwrap(),
    )
    .await;
    let res = h
        .send(messages().header("x-api-key", "client-key"), "{}")
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    read_body(res).await;
    let headers = rx.recv().await.unwrap();
    assert_eq!(headers["authorization"], "Bearer aws-short-term-key");
    assert_eq!(headers["anthropic-workspace-id"], "wrkspc_01AbCd");
    assert!(headers.get("x-api-key").is_none());
}

/// A key that isn't tied to one workspace bills the one a request names.
#[tokio::test]
async fn the_config_names_the_workspace_that_pays() {
    let (handler, mut rx) = recording(|seen| seen.headers);
    for (line, paying) in [
        ("", None),
        (
            "workspace_id = \"wrkspc_operators\"",
            Some("wrkspc_operators"),
        ),
    ] {
        let h = Harness::single_route(
            handler.clone(),
            "",
            &format!("id = \"anthropic\"\nprovider = \"anthropic\"\n{line}"),
            UpstreamAuth::api_key("key").unwrap(),
        )
        .await;
        let named = messages().header("anthropic-workspace-id", "wrkspc_callers");
        read_body(h.send(named, "{}").await).await;
        let headers = rx.recv().await.unwrap();
        let workspace = headers.get("anthropic-workspace-id");
        assert_eq!(workspace.map(|v| v.to_str().unwrap()), paying);
    }
    // The caller's own key, and so their own workspace.
    let h = Harness::passthrough(handler).await;
    let named = messages().header("anthropic-workspace-id", "wrkspc_callers");
    read_body(h.send(named, "{}").await).await;
    let headers = rx.recv().await.unwrap();
    assert_eq!(headers["anthropic-workspace-id"], "wrkspc_callers");
}

#[tokio::test]
async fn bedrock_gets_an_api_key_and_its_own_model_ids() {
    let (handler, mut rx) = recording(|seen| (seen.headers, seen.body));
    let h = Harness::single_route(
        handler,
        "",
        "id = \"bedrock\"\nprovider = \"bedrock\"",
        UpstreamAuth::api_key("bedrock-key").unwrap(),
    )
    .await;
    for (sent, received) in [
        (
            r#"{"model":"claude-opus-5-5","max_tokens":1}"#,
            r#"{"model":"anthropic.claude-opus-5-5","max_tokens":1}"#,
        ),
        // Already a Bedrock id: kept.
        (
            r#"{"model":"anthropic.claude-opus-5-5","max_tokens":1}"#,
            r#"{"model":"anthropic.claude-opus-5-5","max_tokens":1}"#,
        ),
    ] {
        let res = h.send(messages(), sent).await;
        assert_eq!(res.status(), StatusCode::OK);
        read_body(res).await;
        let (headers, body) = rx.recv().await.unwrap();
        assert_eq!(body, received);
        assert_eq!(
            headers["content-length"],
            received.len().to_string().as_str()
        );
        assert_eq!(headers["x-api-key"], "bedrock-key");
        assert!(headers.get("authorization").is_none());
    }
}
