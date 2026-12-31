//! The OpenAI route: `/v1/responses` and `/v1/chat/completions` passthrough
//! for Codex and the OpenAI SDKs, with the provider key as a bearer token.

use super::harness::*;

const OPENAI_KEY: &str = "sk-openai-test";
const EVENTS: &str = "event: response.created\ndata: {\"type\":\"response.created\"}\n\n";

/// The upstream lines of the gateway's only upstream.
const UPSTREAM: &str = "id = \"openai\"\nprovider = \"openai\"";

/// A gateway with only the OpenAI route (plus `extra` config) in front of `handler`.
async fn gateway(handler: Handler, extra: &str) -> Harness {
    let auth = UpstreamAuth::bearer(OPENAI_KEY).unwrap();
    Harness::single_route(handler, extra, UPSTREAM, auth).await
}

/// [`gateway`] whose upstream reports what it received and answers with an SSE stream.
async fn harness(extra: &str) -> (Harness, mpsc::Receiver<Seen>) {
    let (handler, rx) = recording_reply(|seen| seen, || sse(full(StatusCode::OK, EVENTS)));
    (gateway(handler, extra).await, rx)
}

fn responses() -> http::request::Builder {
    Request::post("/v1/responses")
        .header("content-type", "application/json")
        .header("session-id", "codex-session-1")
        .header("originator", "codex_cli_rs")
}

/// [`responses`], carrying `token` as a bearer token.
fn responses_as(token: &str) -> http::request::Builder {
    responses().header("authorization", format!("Bearer {token}"))
}

const BODY: &str = r#"{"model":"gpt-5.5-codex","stream":true,"input":[]}"#;

#[tokio::test]
async fn responses_reach_openai_with_the_provider_key() {
    let (h, mut seen) = harness("").await;
    // The operator's key decides what it bills: the caller's choice of
    // organization or project does not reach OpenAI.
    let req = responses()
        .header("x-api-key", "client-junk")
        .header("openai-organization", "org-other")
        .header("openai-project", "proj_other");
    let res = h.send(req, BODY).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(read_body(res).await, EVENTS);
    let got = seen.recv().await.unwrap();
    assert_eq!(got.uri.path(), "/v1/responses");
    assert_eq!(got.headers["authorization"], format!("Bearer {OPENAI_KEY}"));
    assert!(got.headers.get("x-api-key").is_none());
    assert!(got.headers.get("openai-organization").is_none());
    assert!(got.headers.get("openai-project").is_none());
    assert_eq!(got.headers["session-id"], "codex-session-1");
    assert_eq!(got.body, BODY);
    let record = h.usage_record().await;
    assert_eq!(record["endpoint"], "/v1/responses");
    assert_eq!(record["session_id"], "codex-session-1");
    assert_eq!(record["upstream"], "openai");
    // The main thread of a Codex session.
    assert_eq!(record["request_class"], "main");

    // A spawned thread: a subagent with its parent.
    let spawned = responses()
        .header("thread-id", "thread-2")
        .header("x-codex-parent-thread-id", "thread-1")
        .header("x-openai-subagent", "collab_spawn");
    read_body(h.send(spawned, BODY).await).await;
    seen.recv().await.unwrap();
    let record = h.usage_record().await;
    assert_eq!(record["request_class"], "subagent");
    assert_eq!(record["agent_type"], "collab_spawn");
    assert_eq!(record["agent_id"], "thread-2");
    assert_eq!(record["parent_agent_id"], "thread-1");

    // No upstream of the Anthropic API: Messages is not proxied, and the 404
    // says why.
    let res = h.send(messages(), "{}").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let body = String::from_utf8(read_body(res).await.to_vec()).unwrap();
    assert!(
        body.contains("add an [[upstreams]] entry with provider = \\\"anthropic\\\""),
        "{body}"
    );
}

/// Passthrough: the caller's own OpenAI key, and its choice of organization
/// and project, reach OpenAI unchanged.
#[tokio::test]
async fn a_passthrough_upstream_forwards_the_callers_key() {
    let (handler, mut seen) = recording_reply(|seen| seen, || sse(full(StatusCode::OK, EVENTS)));
    let write = |addr: SocketAddr| {
        let entry = format!("[[upstreams]]\n{UPSTREAM}\nbase_url = \"http://{addr}/v1\"\n");
        config("", &(entry + "provider_key = \"caller\"\n"))
    };
    let resources = with_upstreams(vec![UpstreamResources::new(UpstreamAuth::ForwardCaller)]);
    let h = Harness::configured(handler, write, resources).await;
    let req = responses_as("sk-caller").header("openai-project", "proj_mine");
    let res = h.send(req, BODY).await;
    assert_eq!(res.status(), StatusCode::OK);
    read_body(res).await;
    let got = seen.recv().await.unwrap();
    assert_eq!(got.headers["authorization"], "Bearer sk-caller");
    assert_eq!(got.headers["openai-project"], "proj_mine");
}

#[tokio::test]
async fn gateway_credentials_and_policy_apply_with_openai_errors() {
    let auth = [
        auth_section(""),
        entry("dev", "models = [\"gpt-5.5-*\"]"),
        entry("other", "models = [\"claude-*\"]"),
        entry("capped", "max_output_tokens = 1000"),
    ];
    let (h, mut seen) = harness(&auth.concat()).await;

    // Codex sends its env_key value as a bearer token: here, a gateway token.
    let res = h.send(responses_as(&token("dev")), BODY).await;
    assert_eq!(res.status(), StatusCode::OK);
    read_body(res).await;
    let got = seen.recv().await.unwrap();
    assert_eq!(got.headers["authorization"], format!("Bearer {OPENAI_KEY}"));
    assert_eq!(h.usage_record().await["subject"], "dev");

    let refused = |res: Response<Incoming>, status: StatusCode| async move {
        assert_eq!(res.status(), status);
        let body: serde_json::Value = serde_json::from_slice(&read_body(res).await).unwrap();
        assert!(body["error"]["message"].is_string(), "{body}");
        assert!(
            body.get("type").is_none(),
            "OpenAI shape, not Anthropic's: {body}"
        );
        body["error"]["code"].as_str().unwrap().to_owned()
    };
    let res = h.send(responses(), BODY).await;
    assert_eq!(
        refused(res, StatusCode::UNAUTHORIZED).await,
        "authentication_error"
    );

    let res = h.send(responses_as(&token("other")), BODY).await;
    assert_eq!(
        refused(res, StatusCode::FORBIDDEN).await,
        "permission_error"
    );

    // Under an output-token ceiling, Responses must say max_output_tokens.
    let capped = token("capped");
    let res = h.send(responses_as(&capped), BODY).await;
    assert_eq!(
        refused(res, StatusCode::FORBIDDEN).await,
        "permission_error"
    );
    let res = h
        .send(
            responses_as(&capped),
            r#"{"model":"gpt-5.5-codex","max_output_tokens":800,"input":[]}"#,
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    read_body(res).await;
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 2);
}

/// A Responses stream as OpenAI sends it, ending with usage.
const COMPLETED: &str = "event: response.created\n\
data: {\"type\":\"response.created\",\"response\":{\"model\":\"gpt-5.5-codex\",\"usage\":null}}\n\n\
event: response.output_item.added\n\
data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\",\"name\":\"shell\",\"arguments\":\"\"}}\n\n\
event: response.completed\n\
data: {\"type\":\"response.completed\",\"response\":{\"model\":\"gpt-5.5-codex\",\"output\":[],\"service_tier\":\"default\",\
\"usage\":{\"input_tokens\":12000,\"input_tokens_details\":{\"cached_tokens\":4000,\"cache_write_tokens\":7000,\
\"cache_write_tokens_details\":{\"ttl_30m_tokens\":3000,\"ttl_12h_tokens\":4000}},\"output_tokens\":50}}}\n\n";

#[tokio::test]
async fn responses_usage_and_cost_are_recorded() {
    let h = gateway(
        answering(|| sse(full(StatusCode::OK, COMPLETED))),
        "[pricing]\nversion = \"openai-test\"\n[[pricing.prices]]\nmodels = [\"gpt-5.5-*\"]\n\
         input = \"1.00\"\noutput = \"10.00\"\ncache_read = \"0.10\"\n\
         cache_write = \"1.25\"\ncache_write_long = \"2.50\"\n",
    )
    .await;
    let res = h.send(responses(), BODY).await;
    assert_eq!(read_body(res).await, COMPLETED);
    let record = h.usage_record().await;
    assert_eq!(record["model"], "gpt-5.5-codex");
    assert_eq!(record["usage_status"], "complete");
    // OpenAI's input count includes what the cache gave and what it got.
    assert_eq!(record["input_tokens"], 1000);
    assert_eq!(record["cache_read_input_tokens"], 4000);
    assert_eq!(record["cache_creation_input_tokens"], 7000);
    assert_eq!(record["output_tokens"], 50);
    assert_eq!(record["tool_calls"]["shell"], 1);
    // Per million tokens: 1000 x 1 + 4000 x 0.10 + 3000 x 1.25 + 4000 x 2.50,
    // $0.01515 as OpenAI's prompt caching guide has it, and 50 x 10.
    assert_eq!(record["cost_usd"], "0.01565");
    assert_eq!(record["cost_status"], "complete");
}

#[tokio::test]
async fn chat_completions_pass_through_with_usage() {
    const CHAT: &str = "data: {\"model\":\"gpt-5.5\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}],\"usage\":null}\n\n\
data: {\"model\":\"gpt-5.5\",\"choices\":[],\"usage\":{\"prompt_tokens\":30,\"completion_tokens\":3,\"prompt_tokens_details\":{\"cached_tokens\":10}}}\n\n\
data: [DONE]\n\n";
    let (handler, mut rx) = recording_reply(|seen| seen, || sse(full(StatusCode::OK, CHAT)));
    let h = gateway(handler, "").await;
    let body = r#"{"model":"gpt-5.5","stream":true,"stream_options":{"include_usage":true},"messages":[]}"#;
    // A subagent of OpenCode, which names sessions like no other client.
    let req = Request::post("/v1/chat/completions")
        .header("content-type", "application/json")
        .header("x-session-id", "ses-1")
        .header("x-parent-session-id", "ses-1")
        .header("x-opencode-session-id", "ses-2");
    let res = h.send(req, body).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(read_body(res).await, CHAT);
    let seen = rx.recv().await.unwrap();
    assert_eq!(seen.uri.path(), "/v1/chat/completions");
    assert_eq!(
        seen.headers["authorization"],
        format!("Bearer {OPENAI_KEY}")
    );
    assert_eq!(seen.headers["x-opencode-session-id"], "ses-2");
    assert_eq!(
        seen.body, body,
        "forwarded unchanged: no include_usage rewrite"
    );
    let record = h.usage_record().await;
    assert_eq!(record["endpoint"], "/v1/chat/completions");
    assert_eq!(record["session_id"], "ses-1");
    assert_eq!(record["request_class"], "subagent");
    assert_eq!(record["agent_id"], "ses-2");
    assert_eq!(record["usage_status"], "complete");
    assert_eq!(record["input_tokens"], 20);
    assert_eq!(record["cache_read_input_tokens"], 10);
    assert_eq!(record["output_tokens"], 3);
    // The config has no prices, so it's the list built in that has them.
    assert!(record["cost_usd"].is_string(), "{record}");
    assert_eq!(record["cost_status"], "complete");
    let version = record["pricing_version"].as_str().unwrap();
    assert!(version.starts_with("list-"), "{version}");
}

#[tokio::test]
async fn a_body_past_the_limit_gets_openais_error_shape() {
    let (h, _seen) = harness("").await;
    // The harness allows 1024 bytes.
    let big = format!(r#"{{"input":"{}"}}"#, "x".repeat(2048));
    let res = h.send(responses(), big).await;
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let body: serde_json::Value = serde_json::from_slice(&read_body(res).await).unwrap();
    assert_eq!(body["error"]["code"], "request_too_large", "{body}");
    // A declared length over the limit is refused before forwarding.
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn beyond_the_concurrency_limit_responses_get_a_retryable_503() {
    // An upstream that keeps its stream open, holding the one permit.
    let (_keep, rx) = mpsc::channel::<Bytes>(1);
    let handler = once(rx, |rx| async { channel(rx) });
    let h = gateway(handler, "max_concurrent_requests = 1").await;
    let _held = h
        .send(responses(), r#"{"model":"gpt-5","input":"a"}"#)
        .await;
    let res = h
        .send(responses(), r#"{"model":"gpt-5","input":"b"}"#)
        .await;
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(res.headers()["retry-after"], "1");
    let body: serde_json::Value = serde_json::from_slice(&read_body(res).await).unwrap();
    assert_eq!(body["error"]["code"], "overloaded_error", "{body}");
}
