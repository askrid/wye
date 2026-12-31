use gateway_core::token::{self, NewToken};
use ring::signature::KeyPair;

use super::*;

const NOW: u64 = 1_800_000_000;

/// `explain` for a `/v1/messages` request without a session, at `NOW`.
fn explain_messages(config: &Config, caller: CallerToken<'_>, body: &[u8]) -> Explanation {
    explain(config, "/v1/messages", caller, &none(), body, NOW, &[])
}

/// No headers: a local client's, without a session.
fn none() -> HeaderMap {
    HeaderMap::new()
}

/// A local client's headers, with the session id `id`.
fn session(id: &str) -> HeaderMap {
    request_headers(Some(id), &[]).unwrap()
}

fn config(key: &ring::signature::Ed25519KeyPair, extra_auth: &str) -> Config {
    Config::from_toml_str(&format!(
        "[server]\nlisten = \"127.0.0.1:8080\"\nmax_request_body_bytes = 200\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\nprovider_key = {{ env = \"ANTHROPIC_API_KEY\" }}\n\
         [auth]\naudience = \"wye-prod\"\nsigning_keys = [\"{}\"]\n{extra_auth}\n\
         [cache_diagnostics]\nhash_key = {{ env = \"K\" }}",
        token::encode_public_key(key.public_key().as_ref())
    ))
    .unwrap()
}

fn verifier(config: &Config) -> Verifier {
    Verifier::new(config.auth.as_ref().unwrap(), Vec::new()).unwrap()
}

fn token(key: &ring::signature::Ed25519KeyPair, models: Option<&[&str]>) -> String {
    token::issue(
        key,
        &NewToken {
            sub: "alice",
            aud: "wye-prod",
            iat: NOW,
            exp: NOW + 600,
            models,
            max_output_tokens: None,
        },
    )
}

#[test]
fn explains_forwarding_and_each_refusal() {
    let key = wye_testkit::ed25519_keypair();
    let config = config(&key, "models = [\"claude-*\"]");
    let haiku = br#"{"model":"claude-haiku-4-5","messages":[]}"#;
    let t = token(&key, Some(&["claude-haiku-*"]));

    let ok = explain(
        &config,
        "/v1/messages",
        CallerToken::Token(&t, &verifier(&config)),
        &session("s-1"),
        haiku,
        NOW,
        &[],
    );
    assert!(ok.refused.is_none(), "{}", ok.report());
    let report = ok.report();
    // Wye's own tokens name their key by its thumbprint.
    let kid = token::thumbprint(key.public_key().as_ref().try_into().unwrap());
    assert!(
        report.contains(&format!(
            "\ngateway token: valid; subject alice, key id {kid}, expires at "
        )),
        "{report}"
    );
    assert!(report.contains("by token: claude-haiku-*"), "{report}");
    // A route's only upstream is named by its provider.
    assert!(
        report.contains("\nselection: upstream anthropic, the route's only one\n"),
        "{report}"
    );
    assert_eq!(ok.upstream.as_deref(), Some("anthropic"));
    assert!(
        report.contains("upstream: POST https://api.anthropic.com/v1/messages"),
        "{report}"
    );
    assert!(report.ends_with("decision: forward\n"), "{report}");

    let sonnet = br#"{"model":"claude-sonnet-4-5"}"#;
    let refused = |e: Explanation| e.refused.map(|(status, kind, _)| (status, kind));
    let forbidden = explain_messages(&config, CallerToken::Token(&t, &verifier(&config)), sonnet);
    // The server's message: the model as the client sent it.
    assert_eq!(
        forbidden.refused.as_ref().map(|r| r.2.as_str()),
        Some("this gateway token may not use the model \"claude-sonnet-4-5\"")
    );
    assert_eq!(refused(forbidden), Some((403, "permission_error")));
    assert_eq!(
        refused(explain_messages(&config, CallerToken::None, haiku)),
        Some((401, "authentication_error"))
    );
    assert_eq!(
        refused(explain(
            &config,
            "/v1/messages",
            CallerToken::Token(&t, &verifier(&config)),
            &none(),
            haiku,
            NOW + 601,
            &[]
        )),
        Some((401, "authentication_error"))
    );
    assert_eq!(
        refused(explain_messages(
            &config,
            CallerToken::Token(&t, &verifier(&config)),
            &[b' '; 201]
        )),
        Some((413, "request_too_large"))
    );
    assert_eq!(
        refused(explain_messages(
            &config,
            CallerToken::Token(&t, &verifier(&config)),
            b"{}"
        )),
        Some((400, "invalid_request_error"))
    );
    assert_eq!(
        refused(explain(
            &config,
            "/v1/other",
            CallerToken::Token(&t, &verifier(&config)),
            &none(),
            haiku,
            NOW,
            &[]
        )),
        Some((404, "not_found_error"))
    );
    let other = explain(
        &config,
        "/v1/other",
        CallerToken::None,
        &none(),
        haiku,
        NOW,
        &[],
    );
    assert_eq!(
        other.refused.map(|(_, _, message)| message).as_deref(),
        Some("/v1/other is not an endpoint Wye serves")
    );
    let mut limited = config.clone();
    limited.auth.as_mut().unwrap().max_output_tokens = Some(100);
    let over = br#"{"model":"claude-haiku-4-5","max_tokens":101}"#;
    assert_eq!(
        refused(explain_messages(
            &limited,
            CallerToken::Token(&t, &verifier(&config)),
            over
        )),
        Some((403, "permission_error"))
    );
    let report = explain_messages(
        &limited,
        CallerToken::Token(&t, &verifier(&config)),
        br#"{"model":"claude-haiku-4-5","max_tokens":100}"#,
    )
    .report();
    assert!(report.contains("max_tokens: 100 (ceiling 100)"), "{report}");

    // An output-token ceiling alone still makes the server read the body, so a
    // request without a model is refused, as `serve` refuses it.
    let mut only_ceiling = limited.clone();
    only_ceiling.auth.as_mut().unwrap().models = None;
    let t = token(&key, None);
    assert_eq!(
        refused(explain_messages(
            &only_ceiling,
            CallerToken::Token(&t, &verifier(&only_ceiling)),
            br#"{"max_tokens":10}"#
        )),
        Some((400, "invalid_request_error"))
    );
}

#[test]
fn explains_alias_resolution_before_permissions() {
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\nprovider_key = { env = \"K\" }\n\
         [[aliases]]\nname = \"coding\"\nmodel = \"claude-opus-5-5\"\n",
    )
    .unwrap();
    let report = explain_messages(&config, CallerToken::None, br#"{"model":"coding"}"#).report();
    assert!(
        report.contains("alias: coding resolves to claude-opus-5-5;"),
        "{report}"
    );
    assert!(report.contains("model: claude-opus-5-5;"), "{report}");
    assert!(report.ends_with("decision: forward\n"), "{report}");
}

#[test]
fn explains_upgrade_issues_per_target_without_refusing() {
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\nprovider_key = { env = \"K\" }\n\
         [upgrade_check]\ntargets = [\"claude-opus-4-7\"]\n",
    )
    .unwrap();
    let body = br#"{"model":"claude-opus-4-6","thinking":{"type":"enabled","budget_tokens":9},"messages":[{"role":"system","content":"x"}]}"#;
    let configured = explain_messages(&config, CallerToken::None, body);
    assert!(configured.refused.is_none(), "report only");
    let report = configured.report();
    for rule in ["budget_tokens", "system_role"] {
        assert!(
            report.contains(&format!(
                "upgrade check: claude-opus-4-7 would reject it: {rule} ("
            )),
            "{report}"
        );
    }
    assert_eq!(report.matches("would reject it").count(), 2, "{report}");
    let named = explain(
        &config,
        "/v1/messages",
        CallerToken::None,
        &none(),
        body,
        NOW,
        &[Target::new("claude-opus-4-8").unwrap()],
    );
    let named = named.report();
    assert!(
        named.contains("claude-opus-4-8 would reject it: budget_tokens ("),
        "{named}"
    );
    assert_eq!(named.matches("upgrade check:").count(), 1, "{named}");
    let clean = explain_messages(
        &config,
        CallerToken::None,
        br#"{"model":"claude-opus-4-6"}"#,
    );
    let clean = clean.report();
    assert!(
        clean.contains(
            "upgrade check: it breaks none of the rules that Wye has for claude-opus-4-7"
        ),
        "{clean}"
    );
}

#[test]
fn shows_the_upstream_a_session_goes_to() {
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nid = \"team-a\"\nbase_url = \"https://a.example\"\nprovider_key = { env = \"A\" }\n\
         [[upstreams]]\nprovider = \"anthropic\"\nid = \"team-b\"\nbase_url = \"https://b.example\"\nprovider_key = { env = \"B\" }\n",
    )
    .unwrap();
    for session in ["s-1", "s-2", "s-3", "s-4"] {
        let route = config.routes.anthropic.as_ref().unwrap();
        let ranking = route.rank(session.as_bytes(), None).unwrap();
        let picked = &route.upstreams()[ranking.first()];
        let id = &*picked.id;
        let out = explain(
            &config,
            "/v1/messages",
            CallerToken::None,
            &self::session(session),
            b"{}",
            NOW,
            &[],
        );
        let report = out.report();
        assert!(
            report.contains(&format!(
                "selection: upstream {id} of 2 (cache affinity by session id)"
            )),
            "{report}"
        );
        assert!(
            report.contains(&format!(
                "upstream: POST https://{}/v1/messages",
                picked.authority
            )),
            "{report}"
        );
        assert!(report.contains(&format!(
            "x-api-key from ${}",
            if id == "team-a" { "A" } else { "B" }
        )));
    }
}

#[test]
fn shows_the_upstreams_that_serve_the_model() {
    let entry = |id: &str, lines: &str| {
        format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nid = \"{id}\"\n{lines}\n\
             provider_key = {{ env = \"K\" }}\n"
        )
    };
    let config = |entries: &[String]| {
        Config::from_toml_str(&format!(
            "{}[[aliases]]\nname = \"cheap\"\nmodel = \"qwen3\"\n\
             [[aliases]]\nname = \"gone\"\nmodel = \"gpt-6\"\n",
            entries.concat()
        ))
        .unwrap()
    };
    let selected = |config: &Config, model: &str| {
        let body = format!(r#"{{"model":"{model}"}}"#);
        let report = explain_messages(config, CallerToken::None, body.as_bytes()).report();
        let line = report
            .lines()
            .find(|l| l.starts_with("selection:") || l.contains("not_found_error"));
        line.unwrap().to_owned()
    };
    let claude = "models = [\"claude-*\"]";
    let some = config(&[
        entry("cloud", claude),
        entry("aws", &format!("standby = true\n{claude}")),
        entry("local", "models = [\"qwen3*\"]"),
    ]);
    for (model, line) in [
        (
            "claude-opus-5-6",
            "selection: upstream cloud of 2 that serve claude-opus-5-6 (the only one not standby)",
        ),
        (
            "cheap",
            "selection: upstream local, the only one that serves qwen3",
        ),
        // As the server words it, by the name the client sent.
        (
            "gone",
            "decision: refuse 404 not_found_error: no upstream serves the model \"gone\": add it \
             to the models of an [[upstreams]] entry",
        ),
    ] {
        assert_eq!(selected(&some, model), line);
    }
    // With nobody else for a model, the standbys serve it.
    let rest = config(&[
        entry("cloud", claude),
        entry("b", "standby = true"),
        entry("a", "standby = true"),
    ]);
    assert_eq!(
        selected(&rest, "glm-5"),
        "selection: upstream b of 2 that serve glm-5 (all standby, in config order)"
    );
}

#[test]
fn shows_the_model_with_its_prefix() {
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nid = \"bedrock\"\nprovider = \"bedrock\"\n\
         base_url = \"https://bedrock-mantle.us-east-1.api.aws/anthropic\"\nprovider_key = { env = \"B\" }\n",
    )
    .unwrap();
    for (body, step) in [
        (
            &br#"{"model":"claude-opus-5-5"}"#[..],
            Some("model_prefix: the body names anthropic.claude-opus-5-5 upstream"),
        ),
        (&br#"{"model":"anthropic.claude-opus-5-5"}"#[..], None),
    ] {
        let report = explain_messages(&config, CallerToken::None, body).report();
        assert!(
            report.contains(
                "upstream: POST https://bedrock-mantle.us-east-1.api.aws/anthropic/v1/messages"
            ),
            "{report}"
        );
        assert!(report.contains("x-api-key from $B"), "{report}");
        assert!(!report.contains("the body is not read"), "{report}");
        assert_eq!(report.contains("model_prefix:"), step.is_some(), "{report}");
        if let Some(step) = step {
            assert!(report.contains(step), "{report}");
        }
    }
}

#[test]
fn explains_responses_on_the_openai_route() {
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n[auth]\naudience = \"wye\"\n\
         max_output_tokens = 1000\n\
         signing_keys = [\"11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo\"]\n\
         [[upstreams]]\nprovider = \"openai\"\nid = \"oa\"\n\
         provider_key = { env = \"OPENAI_API_KEY\" }\n",
    )
    .unwrap();
    let dev = || {
        CallerToken::Trusted(Identity {
            subject: "dev".into(),
            key_id: "k1".into(),
            expires_at: NOW + 60,
            models: None,
            max_output_tokens: None,
        })
    };
    let run = |path: &str, body: &[u8]| {
        explain(&config, path, dev(), &session("codex-1"), body, NOW, &[])
    };
    let ok = run(
        "/v1/responses",
        br#"{"model":"gpt-5.5","max_output_tokens":500,"input":[]}"#,
    );
    let report = ok.report();
    assert!(ok.refused.is_none(), "{report}");
    assert!(
        report.contains("max_output_tokens: 500 (ceiling 1000)"),
        "{report}"
    );
    assert!(
        report.contains("provider key: Authorization: Bearer from $OPENAI_API_KEY"),
        "{report}"
    );
    assert!(
        report.contains("upstream: POST https://api.openai.com/v1/responses"),
        "{report}"
    );

    let missing = run("/v1/responses", br#"{"model":"gpt-5.5","input":[]}"#);
    assert_eq!(
        missing.refused.as_ref().map(|r| r.2.as_str()),
        Some("max_output_tokens is required: the output-token ceiling is 1000")
    );

    let messages = run(
        "/v1/messages",
        br#"{"model":"claude-opus-5-5","max_tokens":1}"#,
    );
    assert_eq!(
        messages.refused.as_ref().map(|r| r.2.as_str()),
        Some(
            "no upstream serves /v1/messages: add an [[upstreams]] entry with \
             provider = \"anthropic\""
        )
    );
}

/// The address is the one the provider gives for its SDK, whatever version
/// it has, and a provider on this machine gets no credential.
#[test]
fn explains_an_address_of_its_own_and_no_key() {
    let report = |base_url: &str| {
        let config = Config::from_toml_str(&format!(
            "[[upstreams]]\nprovider = \"openai\"\nbase_url = \"{base_url}\"\n\
             provider_key = {{ env = \"K\" }}\n"
        ))
        .unwrap();
        let body = br#"{"model":"glm-5","messages":[]}"#;
        let path = "/v1/chat/completions";
        explain(
            &config,
            path,
            CallerToken::None,
            &HeaderMap::new(),
            body,
            NOW,
            &[],
        )
        .report()
    };
    for (base_url, at) in [
        (
            "https://api.z.ai/api/paas/v4",
            "https://api.z.ai/api/paas/v4/chat/completions",
        ),
        (
            "https://api.perplexity.ai",
            "https://api.perplexity.ai/chat/completions",
        ),
    ] {
        let report = report(base_url);
        assert!(
            report.contains(&format!("upstream: POST {at}\n")),
            "{report}"
        );
    }
    let local = Config::from_toml_str(
        "[[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://localhost:11434\"\n",
    )
    .unwrap();
    let report = explain_messages(&local, CallerToken::None, b"{}").report();
    assert!(
        report.contains("upstream: POST http://localhost:11434/v1/messages\n"),
        "{report}"
    );
    assert!(
        report.contains("credential: none, for a provider on this machine"),
        "{report}"
    );
}

#[test]
fn shows_the_price_that_applies_at_the_upstream() {
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nid = \"aws\"\nbase_url = \"https://a.example\"\nprovider_key = { env = \"A\" }\n\
         [[upstreams]]\nprovider = \"anthropic\"\nid = \"direct\"\nstandby = true\nbase_url = \"https://b.example\"\nprovider_key = { env = \"B\" }\n\
         [pricing]\nversion = \"v1\"\n\
         [[pricing.prices]]\nmodels = [\"claude-opus-*\"]\nupstreams = [\"aws\"]\n\
         input = \"5.50\"\noutput = \"27.50\"\n\
         [[pricing.prices]]\nmodels = [\"claude-opus-*\"]\ninput = \"5.00\"\noutput = \"25.00\"\n\
         cache_read = \"0.50\"\n",
    )
    .unwrap();
    let report = |body: &[u8]| explain_messages(&config, CallerToken::None, body).report();
    let priced = report(br#"{"model":"claude-opus-5-5"}"#);
    // The standby takes requests only on failover.
    assert!(
        priced.contains(
            "\nselection: upstream aws of 2 (the only one not standby)\n\
             failover: on 429, 529, connect, refused_stream to direct (standby) in that \
             order, for bodies up to 8 MiB\n"
        ),
        "{priced}"
    );
    assert!(
        priced.contains(
            "price: claude-opus-5-5 at aws: input $5.50, output $27.50 per million tokens \
             (pricing version v1)"
        ),
        "{priced}"
    );
    let unpriced = report(br#"{"model":"claude-haiku-5-5"}"#);
    assert!(
        unpriced.contains("price: none for claude-haiku-5-5 at aws"),
        "{unpriced}"
    );
}

#[test]
fn reads_the_body_in_the_servers_order() {
    let aliased = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\nprovider_key = { env = \"K\" }\n\
         [[aliases]]\nname = \"coding\"\nmodel = \"claude-opus-5-5\"\n",
    )
    .unwrap();
    let anonymous = |path: &str, body: &[u8]| {
        explain(&aliased, path, CallerToken::None, &none(), body, NOW, &[]).refused
    };
    // With an alias alone the server reads only to the model: the provider
    // answers the rest.
    let late_error = br#"{"model":"coding","max_tokens":4096.0,"messages":[]}"#;
    assert_eq!(anonymous("/v1/messages", late_error), None);
    // The query string Claude Code sends is not part of the path.
    assert_eq!(
        anonymous("/v1/messages?beta=true", br#"{"model":"m"}"#),
        None
    );

    // Under permissions, the model is decided first; the rest streams after.
    let key = wye_testkit::ed25519_keypair();
    let config = config(&key, "");
    let verifier = verifier(&config);
    let t = token(&key, Some(&["claude-haiku-*"]));
    let status = |body: &[u8]| {
        let credential = CallerToken::Token(&t, &verifier);
        explain(&config, "/v1/messages", credential, &none(), body, NOW, &[])
            .refused
            .map(|(status, ..)| status)
    };
    assert_eq!(
        status(br#"{"model":"claude-opus-5-5","max_tokens":4096.0}"#),
        Some(403)
    );
    // No ceiling: the field is the provider's to judge.
    assert_eq!(
        status(br#"{"model":"claude-haiku-4-5","max_tokens":4096.0}"#),
        None
    );
    // Under a ceiling, a value it cannot read is refused.
    let capped = self::config(&key, "max_output_tokens = 1000");
    let verifier = self::verifier(&capped);
    let credential = CallerToken::Token(&t, &verifier);
    let body = br#"{"model":"claude-haiku-4-5","max_tokens":4096.0}"#;
    let refused = explain(&capped, "/v1/messages", credential, &none(), body, NOW, &[]).refused;
    assert_eq!(refused.map(|(status, ..)| status), Some(400));
}

/// Chat Completions has no agent of its own, so its sessions are the ones
/// that any agent names.
#[test]
fn chat_completions_routes_by_the_session_an_agent_names() {
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"openai\"\nid = \"a\"\nprovider_key = { env = \"A\" }\n\
         [[upstreams]]\nprovider = \"openai\"\nid = \"b\"\nprovider_key = { env = \"B\" }\n",
    )
    .unwrap();
    let report = |lines: &[&str]| {
        let headers = request_headers(None, lines).unwrap();
        let body = br#"{"model":"gpt-5"}"#;
        let path = "/v1/chat/completions";
        explain(&config, path, CallerToken::None, &headers, body, NOW, &[]).report()
    };
    let named = report(&["x-session-id: s-1"]);
    assert!(named.contains("cache affinity by session id"), "{named}");
    // Another agent's name for the same session gives the same answer.
    assert_eq!(report(&["agent-session-id: s-1"]), named);
    let unnamed = report(&[]);
    assert!(
        unnamed.contains("cache affinity by nothing: no session id or token"),
        "{unnamed}"
    );
}

#[test]
fn a_passthrough_names_the_callers_credential() {
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\nforward_caller_credential = true\n",
    )
    .unwrap();
    let report = explain_messages(&config, CallerToken::None, b"{}").report();
    assert!(
        report.contains(
            "\ngateway token: not required (no [auth]); a local client: a loopback Host, \
             no Origin\n"
        ),
        "{report}"
    );
    assert!(
        report.contains("\ncredential: the caller's own (passthrough)\n"),
        "{report}"
    );
    assert!(report.ends_with("decision: forward\n"), "{report}");
}

/// Without `[auth]`, a request a web page may have sent is refused, as the
/// server refuses it; without headers, the request is a local client's.
#[test]
fn a_web_pages_request_is_refused_without_auth() {
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\nforward_caller_credential = true\n",
    )
    .unwrap();
    let with = |lines: &[&str]| {
        let headers = request_headers(None, lines).unwrap();
        explain(
            &config,
            "/v1/messages",
            CallerToken::None,
            &headers,
            b"{}",
            NOW,
            &[],
        )
    };
    assert_eq!(with(&[]).refused, None);
    assert_eq!(with(&["Host: localhost:8080"]).refused, None);
    for lines in [
        &["Host: rebound.evil.example:8080"][..],
        &["Origin: http://evil.example"][..],
        &["Sec-Fetch-Site: cross-site"][..],
    ] {
        let out = with(lines);
        let (status, kind, message) = out.refused.clone().unwrap();
        assert_eq!((status, kind), (403, "permission_error"), "{lines:?}");
        assert_eq!(Some(&*message), Refusal::WebPage.fixed_message());
        assert!(
            out.report()
                .contains("decision: refuse 403 permission_error: a gateway without [auth]")
        );
    }
}

#[test]
fn request_headers_take_curls_form_and_place_the_session() {
    let lines = ["Origin: http://evil.example", "x-a:b", "x-session-id: s-2"];
    let headers = request_headers(Some("s-1"), &lines).unwrap();
    assert_eq!(headers["origin"], "http://evil.example");
    assert_eq!(headers["x-a"], "b");
    assert_eq!(session_id(&headers).unwrap(), "s-1");
    assert!(request_headers(None, &["no colon"]).is_err());
    assert!(request_headers(None, &["bad name: x"]).is_err());
}
