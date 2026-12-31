//! `wye explain` against the server: for the same config, credential, and
//! body, both give the same answer, word for word.

use wye::{CallerToken, explain};

use super::harness::*;

#[tokio::test]
async fn explain_and_the_server_answer_alike() {
    let config = [
        auth_section(
            "models = [\"claude-sonnet-*\", \"claude-haiku-*\"]\nmax_output_tokens = 1000",
        ),
        entry("haiku", "models = [\"claude-haiku-*\"]"),
        entry("capped", "max_output_tokens = 10"),
        "[[aliases]]\nname = \"coding\"\nmodel = \"claude-opus-5-5\"".to_owned(),
    ];
    let h = Harness::keyed(ok(), &config.concat()).await;
    let verifier = wye::verifier(&h.config, Path::new("/"), None, None);
    let verifier = verifier.unwrap().unwrap().current();

    let (open, haiku_only, capped) = (token("alice"), token("haiku"), token("capped"));
    let cases: [(&str, &str, &str); 9] = [
        (
            "allowed",
            &open,
            r#"{"model":"claude-sonnet-4-5","max_tokens":5}"#,
        ),
        (
            "beyond config",
            &open,
            r#"{"model":"claude-opus-5-5","max_tokens":5}"#,
        ),
        (
            "alias to a forbidden model",
            &open,
            r#"{"model":"coding","max_tokens":5}"#,
        ),
        (
            "beyond the token",
            &haiku_only,
            r#"{"model":"claude-sonnet-4-5","max_tokens":5}"#,
        ),
        (
            "over config's ceiling",
            &open,
            r#"{"model":"claude-haiku-4-5","max_tokens":5000}"#,
        ),
        (
            "over the token's ceiling",
            &capped,
            r#"{"max_tokens":50,"model":"claude-haiku-4-5"}"#,
        ),
        ("no model", &open, r#"{"max_tokens":5,"messages":[]}"#),
        (
            "a second model",
            &open,
            r#"{"model":"claude-haiku-4-5","max_tokens":5,"model":"x"}"#,
        ),
        ("not JSON", &open, "not json"),
    ];
    for (name, token, body) in cases {
        let explained = explain(
            &h.config,
            "/v1/messages",
            CallerToken::Token(token, &verifier),
            &HeaderMap::new(),
            body.as_bytes(),
            now(),
            &[],
        );
        let served = refusal(h.send(bearer(token), body.to_owned()).await).await;
        assert_eq!(served, owned(explained.refused), "{name}");
        h.usage_record().await;
    }
}

/// The headers can say that Wye would not read the body as the provider does.
#[tokio::test]
async fn explain_and_the_server_refuse_the_same_headers() {
    let auth = auth_section("models = [\"claude-haiku-*\"]");
    let h = Harness::keyed(ok(), &auth).await;
    let verifier = wye::verifier(&h.config, Path::new("/"), None, None);
    let verifier = verifier.unwrap().unwrap().current();
    let token = token("alice");
    let body = r#"{"model":"claude-haiku-4-5","max_tokens":5}"#;
    for (name, value) in [
        ("content-encoding", "identity"),
        ("content-encoding", "gzip"),
        ("content-type", "application/json; charset=utf-16"),
        ("content-type", "multipart/form-data; boundary=x"),
    ] {
        let mut request = bearer(&token);
        let headers = request.headers_mut().unwrap();
        headers.insert(name, http::HeaderValue::from_static(value));
        let explained = explain(
            &h.config,
            "/v1/messages",
            CallerToken::Token(&token, &verifier),
            headers,
            body.as_bytes(),
            now(),
            &[],
        );
        let served = refusal(h.send(request, body).await).await;
        assert_eq!(served, owned(explained.refused), "{name}: {value}");
    }
}

/// The same agreement on the OpenAI route, whose errors carry the kind as
/// `code`, for an API no route serves, and for an endpoint that callers who
/// share an account don't get.
#[tokio::test]
async fn explain_and_the_server_answer_alike_on_responses() {
    let auth = auth_section("models = [\"gpt-5*\"]\nmax_output_tokens = 1000");
    let h = Harness::keyed(
        ok(),
        &format!("provider = \"openai\"\nid = \"openai\"\n{auth}"),
    )
    .await;
    let verifier = wye::verifier(&h.config, Path::new("/"), None, None);
    let verifier = verifier.unwrap().unwrap().current();
    let open = token("alice");
    let cases: [(&str, &str, &str); 8] = [
        (
            "allowed",
            "/v1/responses",
            r#"{"model":"gpt-5","max_output_tokens":5}"#,
        ),
        (
            "beyond config",
            "/v1/responses",
            r#"{"model":"o3","max_output_tokens":5}"#,
        ),
        (
            "over the ceiling",
            "/v1/responses",
            r#"{"model":"gpt-5","max_output_tokens":5000}"#,
        ),
        (
            "no ceiling field",
            "/v1/responses",
            r#"{"model":"gpt-5","input":[]}"#,
        ),
        (
            "a second value",
            "/v1/responses",
            r#"{"model":"gpt-5","max_output_tokens":5}{"x":1}"#,
        ),
        (
            "no model",
            "/v1/images/generations",
            r#"{"prompt":"a cat"}"#,
        ),
        (
            "no route",
            "/v1/messages",
            r#"{"model":"claude-haiku-4-5","max_tokens":5}"#,
        ),
        ("not shared", "/v1/files", "{}"),
    ];
    for (name, path, body) in cases {
        let explained = explain(
            &h.config,
            path,
            CallerToken::Token(&open, &verifier),
            &HeaderMap::new(),
            body.as_bytes(),
            now(),
            &[],
        );
        let req = Request::post(path)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {open}"));
        let served = refusal(h.send(req, body.to_owned()).await).await;
        assert_eq!(served, owned(explained.refused), "{name}");
        // What no provider could get leaves no record.
        if !["no route", "not shared"].contains(&name) {
            h.usage_record().await;
        }
    }
}
