use gateway_core::{
    config::Algorithm,
    token::{self, IssuerKeys},
};
use wye_testkit::jwt::{IdpKey, jwks};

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
    request_headers(&[&format!("X-Claude-Code-Session-Id: {id}")]).unwrap()
}

/// A config with `[auth]` and these lines in it, and alice's token `wye_a`,
/// which is for Haiku.
fn config(auth: &str) -> Config {
    Config::from_toml_str(&format!(
        "[server]\nlisten = \"127.0.0.1:8080\"\nmax_request_body_bytes = 200\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\nprovider_key = {{ env = \"ANTHROPIC_API_KEY\" }}\n\
         [auth]\n{auth}\n\
         [[auth.tokens]]\nname = \"alice\"\nsha256 = \"{}\"\nmodels = [\"claude-haiku-*\"]\n",
        token::hash("wye_a")
    ))
    .unwrap()
}

fn verifier(config: &Config) -> Verifier {
    Verifier::new(config.auth.as_ref().unwrap(), None)
}

#[test]
fn explains_forwarding_and_each_refusal() {
    let config = config("models = [\"claude-*\"]");
    let haiku = br#"{"model":"claude-haiku-4-5","messages":[]}"#;
    let t = "wye_a";

    let ok = explain(
        &config,
        "/v1/messages",
        CallerToken::Token(t, &verifier(&config)),
        &session("s-1"),
        haiku,
        NOW,
        &[],
    );
    assert!(ok.refused.is_none(), "{}", ok.report());
    let report = ok.report();
    assert!(
        report.contains("\ngateway token: alice, from [[auth.tokens]]\n"),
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
    let forbidden = explain_messages(&config, CallerToken::Token(t, &verifier(&config)), sonnet);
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
        refused(explain_messages(
            &config,
            CallerToken::Token("wye_b", &verifier(&config)),
            haiku
        )),
        Some((401, "authentication_error"))
    );
    assert_eq!(
        refused(explain_messages(
            &config,
            CallerToken::Token(t, &verifier(&config)),
            &[b' '; 201]
        )),
        Some((413, "request_too_large"))
    );
    assert_eq!(
        refused(explain_messages(
            &config,
            CallerToken::Token(t, &verifier(&config)),
            b"{}"
        )),
        Some((400, "invalid_request_error"))
    );
    assert_eq!(
        refused(explain(
            &config,
            "/v1/other",
            CallerToken::Token(t, &verifier(&config)),
            &none(),
            haiku,
            NOW,
            &[]
        )),
        Some((404, "not_found_error"))
    );
    let other = explain(
        &config,
        "/v2/messages",
        CallerToken::None,
        &none(),
        haiku,
        NOW,
        &[],
    );
    assert_eq!(
        other.refused.map(|(_, _, message)| message).as_deref(),
        Some("/v2/messages is not an endpoint Wye serves")
    );
    let mut limited = config.clone();
    limited.auth.as_mut().unwrap().max_output_tokens = Some(100);
    let over = br#"{"model":"claude-haiku-4-5","max_tokens":101}"#;
    assert_eq!(
        refused(explain_messages(
            &limited,
            CallerToken::Token(t, &verifier(&config)),
            over
        )),
        Some((403, "permission_error"))
    );
    let report = explain_messages(
        &limited,
        CallerToken::Token(t, &verifier(&config)),
        br#"{"model":"claude-haiku-4-5","max_tokens":100}"#,
    )
    .report();
    assert!(report.contains("max_tokens: 100 (ceiling 100)"), "{report}");

    // A ceiling needs no model to look at.
    let mut only_ceiling = limited.clone();
    let auth = only_ceiling.auth.as_mut().unwrap();
    (auth.models, auth.tokens[0].models) = (None, None);
    for (body, decision) in [
        (&br#"{"max_tokens":100}"#[..], None),
        (br#"{"max_tokens":101}"#, Some((403, "permission_error"))),
    ] {
        let verifier = verifier(&only_ceiling);
        let caller = CallerToken::Token(t, &verifier);
        let explained = explain_messages(&only_ceiling, caller, body);
        assert_eq!(refused(explained), decision);
    }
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
        report.contains("alias: coding resolves to claude-opus-5-5\n"),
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
            "credential: the key from ${}\n",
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
fn shows_what_the_provider_gets_in_the_place_of_the_model() {
    let after_selection = |entry: &str, body: &str| {
        let config = Config::from_toml_str(&format!(
            "[[upstreams]]\n{entry}\nprovider_key = {{ env = \"K\" }}\n\
             [[aliases]]\nname = \"coding\"\nmodel = \"claude-opus-5-6\"\n"
        ))
        .unwrap();
        let report = explain_messages(&config, CallerToken::None, body.as_bytes()).report();
        let (_, rest) = report.split_once("the route's only one\n").unwrap();
        let (steps, _) = rest.split_once("credential: the key from $K\n").unwrap();
        steps.to_owned()
    };
    let bedrock = "provider = \"bedrock\"\n\
                   base_url = \"https://bedrock-mantle.us-east-1.api.aws/anthropic\"";
    let vertex = "provider = \"vertex\"\n\
                  base_url = \"https://aiplatform.googleapis.com/v1/projects/p/locations/global\"";
    let messages =
        "upstream: POST https://bedrock-mantle.us-east-1.api.aws/anthropic/v1/messages\n";
    let models = "upstream: POST https://aiplatform.googleapis.com/v1/projects/p/locations/global/\
                  publishers/anthropic/models/";
    for (entry, body, steps) in [
        (
            bedrock,
            r#"{"model":"claude-opus-5-5"}"#,
            format!(
                "{messages}change: \"model\":\"claude-opus-5-5\" becomes \
                 \"model\":\"anthropic.claude-opus-5-5\"\n"
            ),
        ),
        (
            bedrock,
            r#"{"model":"anthropic.claude-opus-5-5"}"#,
            messages.to_owned(),
        ),
        (
            vertex,
            r#"{"model":"coding","stream":true}"#,
            format!(
                "{models}claude-opus-5-6:streamRawPredict\nchange: \"model\":\"coding\" becomes \
                 \"anthropic_version\":\"vertex-2023-10-16\"\n"
            ),
        ),
    ] {
        assert_eq!(after_selection(entry, body), steps);
    }
}

#[test]
fn explains_responses_on_the_openai_route() {
    let config = Config::from_toml_str(&format!(
        "[server]\nlisten = \"127.0.0.1:8080\"\n[auth]\nmax_output_tokens = 1000\n\
             [[auth.tokens]]\nname = \"dev\"\nsha256 = \"{}\"\n\
             [[upstreams]]\nprovider = \"openai\"\nid = \"oa\"\n\
             provider_key = {{ env = \"OPENAI_API_KEY\" }}\n",
        token::hash("wye_dev")
    ))
    .unwrap();
    let dev = || CallerToken::Trusted(config.auth.as_ref().unwrap().tokens[0].identity());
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
        report.contains("credential: the key from $OPENAI_API_KEY"),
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
            "no upstream serves the Anthropic API: add an [[upstreams]] entry with \
             provider = \"anthropic\""
        )
    );
}

/// Whose token it is, where the gateway knows it from, and when it ends.
#[test]
fn explains_a_token() {
    let config = Config::from_toml_str(&format!(
        "[[upstreams]]\nprovider = \"anthropic\"\n\
         [[auth.tokens]]\nname = \"alice\"\nsha256 = \"{}\"\nexpires = 2027-04-01\n\
         [[auth.identity_providers]]\nissuer = \"https://idp.example\"\naudience = \"wye\"\n\
         jwks_file = \"idp.jwks\"\n",
        token::hash("wye_a")
    ))
    .unwrap();
    let key = IdpKey::rs256();
    let jwks = jwks(&[(&key, "k1")]);
    let keys = IssuerKeys::parse(jwks.as_bytes(), Algorithm::Rs256).unwrap();
    let verifier = Verifier::new(config.auth.as_ref().unwrap(), [keys]);
    let claims = format!(
        r#"{{"iss":"https://idp.example","aud":"wye","sub":"carol","iat":{NOW},"exp":{}}}"#,
        NOW + 3600
    );
    let carols = key.token("k1", &claims);
    let at = |token: &str, now| {
        let caller = CallerToken::Token(token, &verifier);
        let body = br#"{"model":"claude-haiku-4-5"}"#;
        explain(&config, "/v1/messages", caller, &none(), body, now, &[]).report()
    };
    for (token, line) in [
        (
            "wye_a",
            "gateway token: alice, from [[auth.tokens]], until 2027-04-01 00:00:00 UTC",
        ),
        (
            &carols,
            "gateway token: carol, from an identity provider, until 2027-01-15 09:00:00 UTC",
        ),
    ] {
        let report = at(token, NOW);
        assert!(report.contains(&format!("\n{line}\n")), "{report}");
        let later = at(token, NOW + 90 * 86_400);
        assert!(
            later.ends_with("decision: refuse 401 authentication_error: token has expired\n"),
            "{later}"
        );
    }
}

/// Two providers of the OpenAI API, the first of which lists its models. With
/// `auth`, `[auth]` has these lines and one token, which every request has.
fn explain_at_two(auth: Option<&str>, path: &str, headers: &[&str], body: &[u8]) -> Explanation {
    let auth = auth.map_or(String::new(), |lines| {
        let hash = token::hash("wye_a");
        format!("[auth]\n{lines}\n[[auth.tokens]]\nname = \"alice\"\nsha256 = \"{hash}\"\n")
    });
    let config = Config::from_toml_str(&format!(
        "[[upstreams]]\nprovider = \"openai\"\nid = \"local\"\nmodels = [\"qwen*\"]\n\
         base_url = \"http://localhost:11434/v1\"\n\
         [[upstreams]]\nprovider = \"openai\"\nid = \"cloud\"\n\
         base_url = \"https://api.openai.com/v1\"\nprovider_key = {{ env = \"OPENAI_API_KEY\" }}\n\
         {auth}"
    ))
    .unwrap();
    let caller = match &config.auth {
        Some(auth) => CallerToken::Trusted(auth.tokens[0].identity()),
        None => CallerToken::None,
    };
    let headers = request_headers(headers).unwrap();
    explain(&config, path, caller, &headers, body, NOW, &[])
}

/// A file goes to one upstream unread, whatever its size, unless others share
/// the account.
#[test]
fn explains_an_endpoint_that_wye_does_not_know() {
    let file = vec![b'x'; 40 << 20];
    let report = |auth| explain_at_two(auth, "/v1/files?a=b", &[], &file).report();
    assert_eq!(
        report(None),
        "endpoint: /v1/files, which Wye doesn't know; the body is not read\n\
         gateway token: not required (no [auth]); a local client: a loopback Host, no Origin\n\
         selection: upstream cloud, the one for requests whose model Wye can't tell\n\
         upstream: https://api.openai.com/v1/files\n\
         credential: the key from $OPENAI_API_KEY\n\
         decision: forward\n"
    );
    let shared = report(Some(""));
    assert!(
        shared.ends_with(
            "decision: refuse 404 not_found_error: the callers of this gateway share an \
             account, so it passes on nothing that could show or delete what another one \
             stored there\n"
        ),
        "{shared}"
    );
}

/// Neither a form nor a request without a model says which upstream serves
/// it, and a list of allowed models lets neither through.
#[test]
fn explains_a_request_without_a_readable_model() {
    let models = "models = [\"gpt-*\"]";
    for (path, headers, body, step, status) in [
        (
            "/v1/audio/transcriptions",
            &["Content-Type: multipart/form-data; boundary=x"][..],
            "--x",
            "the body is not read\n",
            403,
        ),
        (
            "/v1/images/generations",
            &[],
            r#"{"prompt":"a cat"}"#,
            "\nmodel: the body names none\n",
            400,
        ),
    ] {
        let run = |auth| explain_at_two(auth, path, headers, body.as_bytes());
        let explained = run(None);
        let report = explained.report();
        assert!(report.contains(step), "{report}");
        assert_eq!(explained.upstream.as_deref(), Some("cloud"), "{report}");
        assert!(!report.contains("price"), "{report}");
        assert_eq!(run(Some(models)).refused.unwrap().0, status);
    }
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
    // A model that `[pricing]` leaves out has the price built in.
    let listed = report(br#"{"model":"claude-haiku-5-5"}"#);
    assert!(
        listed.contains("price: claude-haiku-5-5 at aws: input $0.10, output $0.50, "),
        "{listed}"
    );
    assert!(listed.contains("(pricing version list-20"), "{listed}");
    let unpriced = report(br#"{"model":"my-own-model"}"#);
    assert!(
        unpriced.contains("price: none for my-own-model at aws"),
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
    let twice = br#"{"model":"coding","model":"coding"}"#;
    assert_eq!(anonymous("/v1/messages", twice), None);
    // The query string Claude Code sends is not part of the path.
    assert_eq!(
        anonymous("/v1/messages?beta=true", br#"{"model":"m"}"#),
        None
    );

    // Under permissions, the model is decided first; the rest streams after.
    let config = config("");
    let verifier = verifier(&config);
    let status = |body: &[u8]| {
        let credential = CallerToken::Token("wye_a", &verifier);
        explain(&config, "/v1/messages", credential, &none(), body, NOW, &[])
            .refused
            .map(|(status, ..)| status)
    };
    let twice = |model| format!(r#"{{"model":"{model}","model":"{model}"}}"#);
    assert_eq!(status(twice("claude-opus-5-5").as_bytes()), Some(403));
    assert_eq!(status(twice("claude-haiku-4-5").as_bytes()), Some(400));
    // No ceiling: the field is the provider's to judge.
    assert_eq!(
        status(br#"{"model":"claude-haiku-4-5","max_tokens":4096.0}"#),
        None
    );
    // Under a ceiling, a value it cannot read is refused.
    let capped = self::config("max_output_tokens = 1000");
    let verifier = self::verifier(&capped);
    let credential = CallerToken::Token("wye_a", &verifier);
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
        let headers = request_headers(lines).unwrap();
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
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\nprovider_key = \"caller\"\n",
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

/// A value may be a token.
#[test]
fn headers_of_the_config_are_named_without_their_values() {
    let report = |headers: &str| {
        let entry = "[[upstreams]]\nprovider = \"anthropic\"";
        let config = Config::from_toml_str(&format!("{entry}\n{headers}")).unwrap();
        explain_messages(&config, CallerToken::None, b"{}").report()
    };
    let named = report("headers = { X-Team = \"sk-SECRET\", x-token = { env = \"TOKEN\" } }");
    assert!(
        named.contains("(passthrough)\nheaders: x-team, x-token, from the config\n"),
        "{named}"
    );
    assert!(!report("").contains("headers:"));
}

/// Without `[auth]`, a request a web page may have sent is refused, as the
/// server refuses it; without headers, the request is a local client's.
#[test]
fn a_web_pages_request_is_refused_without_auth() {
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\nprovider_key = \"caller\"\n",
    )
    .unwrap();
    let with = |lines: &[&str]| {
        let headers = request_headers(lines).unwrap();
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
fn request_headers_take_curls_form() {
    let lines = ["Origin: http://evil.example", "x-a:b", "x-session-id: s-1"];
    let headers = request_headers(&lines).unwrap();
    assert_eq!(headers["origin"], "http://evil.example");
    assert_eq!(headers["x-a"], "b");
    assert_eq!(headers["x-session-id"], "s-1");
    assert!(request_headers(&["no colon"]).is_err());
    assert!(request_headers(&["bad name: x"]).is_err());
}
