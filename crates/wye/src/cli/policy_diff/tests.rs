use gateway_core::token;

use super::*;

/// A config listening on `listen`, with `auth` after `[auth]` (none when
/// empty) and `rest` appended.
fn config(listen: &str, auth: Option<&str>, rest: &str) -> Config {
    let auth = auth.map_or(String::new(), |auth| format!("[auth]\n{auth}\n"));
    Config::from_toml_str(&format!(
        "[server]\nlisten = \"{listen}\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\nprovider_key = {{ env = \"K\" }}\n\
         {auth}{rest}"
    ))
    .unwrap()
}

fn own(models: &str, extra: &str) -> String {
    own_keys(models, extra, &[[7; 32]])
}

/// Wye's own tokens, signed by `keys`.
fn own_keys(models: &str, extra: &str, keys: &[[u8; 32]]) -> String {
    let keys: Vec<String> = keys
        .iter()
        .map(|key| format!("\"{}\"", token::encode_public_key(key)))
        .collect();
    format!(
        "audience = \"wye-prod\"\n{models}\n{extra}\nsigning_keys = [{}]\n",
        keys.join(", ")
    )
}

#[test]
fn narrowing_a_model_list_is_not_widening_and_a_new_model_is() {
    let old = config(
        "127.0.0.1:8080",
        Some(&own(r#"models = ["claude-*"]"#, "")),
        "",
    );
    let narrower = config(
        "127.0.0.1:8080",
        Some(&own(
            r#"models = ["claude-opus-*", "claude-haiku-5-5"]"#,
            "",
        )),
        "",
    );
    let diff = policy_diff(&old, &narrower);
    assert!(!diff.widens(), "{}", diff.report());
    assert!(
        diff.report()
            .contains("narrows: [auth] models: claude-* no longer allowed"),
        "{}",
        diff.report()
    );

    let diff = policy_diff(&narrower, &old);
    assert!(diff.widens());
    assert!(
        diff.report()
            .contains("widens: [auth] models: claude-* newly allowed"),
        "{}",
        diff.report()
    );

    let unlimited = config("127.0.0.1:8080", Some(&own("", "")), "");
    let report = policy_diff(&old, &unlimited).report();
    assert!(
        report.contains("widens: [auth] models: every model allowed"),
        "{report}"
    );

    let diff = policy_diff(&old, &old);
    assert!(!diff.widens());
    assert_eq!(diff.report(), "result: no access widened\n");
}

#[test]
fn ceilings_signers_and_exposure_widen() {
    let old = config(
        "127.0.0.1:8080",
        Some(&own(
            "",
            "max_output_tokens = 32000\nmax_gateway_token_ttl = \"1d\"",
        )),
        "",
    );
    let new = config(
        "0.0.0.0:8080",
        Some(&own_keys(
            "",
            "max_output_tokens = 64000\nmax_gateway_token_ttl = \"7d\"",
            &[[7; 32], [8; 32]],
        )),
        "",
    );
    let report = policy_diff(&old, &new).report();
    let added = token::thumbprint(&[8; 32]);
    for line in [
        "widens: server.listen: 127.0.0.1:8080 -> 0.0.0.0:8080, reachable beyond this machine",
        "widens: [auth] max_output_tokens: 32000 -> 64000",
        "widens: [auth] max_gateway_token_ttl: 1d -> 7d",
        &format!("widens: [auth] signing_keys {added}: a new signing key is trusted"),
        "result: access widened (4)",
    ] {
        assert!(report.contains(line), "{line}\n{report}");
    }
    let report = policy_diff(&new, &old).report();
    assert!(
        report.contains(&format!(
            "narrows: [auth] signing_keys {added}: no longer trusted"
        )),
        "{report}"
    );
    // The same keys in another order change nothing.
    let reordered = config(
        "0.0.0.0:8080",
        Some(&own_keys(
            "",
            "max_output_tokens = 64000\nmax_gateway_token_ttl = \"7d\"",
            &[[8; 32], [7; 32]],
        )),
        "",
    );
    let diff = policy_diff(&new, &reordered);
    assert_eq!(diff.report(), "result: no access widened\n");
    assert!(report.contains("result: no access widened"), "{report}");

    let open = config("127.0.0.1:8080", None, "");
    let report = policy_diff(&old, &open).report();
    assert!(
        report.contains("widens: [auth] removed: no gateway token is required"),
        "{report}"
    );
}

#[test]
fn identity_provider_grants_compare_per_claim_value() {
    let issuer = |grants: &str| {
        format!(
            "[[auth.identity_providers]]\nissuer = \"https://idp.example\"\naudience = \"wye\"\n\
             algorithm = \"EdDSA\"\njwks_file = \"idp.jwks\"\n{grants}"
        )
    };
    let grant = |value: &str, models: &str| {
        format!(
            "[[auth.identity_providers.grants]]\nclaim = \"groups\"\nvalue = \"{value}\"\nmodels = {models}\n"
        )
    };
    let old = config(
        "127.0.0.1:8080",
        Some(&issuer(&grant("eng", r#"["claude-sonnet-*"]"#))),
        "",
    );
    let new = config(
        "127.0.0.1:8080",
        Some(&issuer(&format!(
            "{}{}",
            grant("eng", r#"["claude-sonnet-*", "claude-opus-*"]"#),
            grant("ops", r#"["claude-haiku-*"]"#)
        ))),
        "",
    );
    let report = policy_diff(&old, &new).report();
    for line in [
        "widens: [[auth.identity_providers]] https://idp.example grant groups=eng: claude-opus-* newly allowed",
        "widens: [[auth.identity_providers]] https://idp.example grant groups=ops: claude-haiku-* newly allowed",
    ] {
        assert!(report.contains(line), "{line}\n{report}");
    }
    let ungranted = config("127.0.0.1:8080", Some(&issuer("")), "");
    let report = policy_diff(&old, &ungranted).report();
    assert!(
        report.contains(
            "widens: [[auth.identity_providers]] https://idp.example: grants removed, every \
             gateway token may use the models in [auth] models"
        ),
        "{report}"
    );
    let other = config(
        "127.0.0.1:8080",
        Some(&issuer("").replace("idp.example", "other.example")),
        "",
    );
    let report = policy_diff(&old, &other).report();
    assert!(
        report.contains("widens: [[auth.identity_providers]] https://other.example: tokens from this identity provider accepted"),
        "{report}"
    );
}

/// A config of these `[[upstreams]]` entries, each its own lines.
fn upstream_entries(entries: &[&str]) -> Config {
    let entries: Vec<String> = entries
        .iter()
        .map(|entry| format!("[[upstreams]]\n{entry}\n"))
        .collect();
    Config::from_toml_str(&entries.concat()).unwrap()
}

/// The lines about a change from `old`'s entries to `new`'s, without the
/// result.
fn between(old: &[&str], new: &[&str]) -> Vec<String> {
    let diff = policy_diff(&upstream_entries(old), &upstream_entries(new));
    let report = diff.report();
    let mut lines: Vec<String> = report.lines().map(str::to_owned).collect();
    let result = lines.pop().unwrap();
    assert_eq!(result.contains("access widened ("), diff.widens());
    lines
}

const A: &str = "provider = \"anthropic\"\nid = \"a\"\nprovider_key = { env = \"A\" }";

#[test]
fn an_upstream_widens_only_with_a_new_address() {
    let bedrock = |rest: &str| {
        format!(
            "provider = \"bedrock\"\nid = \"b\"\nprovider_key = {{ env = \"B\" }}\n\
             base_url = \"https://bedrock-mantle.us-east-1.api.aws/anthropic\"\n{rest}"
        )
    };
    let b = bedrock("");
    assert_eq!(
        between(&[A], &[A, &b]),
        [
            "widens: upstreams \"b\": requests go to a new address, \
             bedrock-mantle.us-east-1.api.aws",
            "changes: upstreams \"b\" added \
             (https://bedrock-mantle.us-east-1.api.aws/anthropic/v1)",
        ]
    );
    assert_eq!(
        between(&[A, &b], &[A]),
        ["changes: upstreams \"b\" removed"]
    );
    // Another account at an address that gets requests already.
    let second = A.replace("\"a\"", "\"a2\"");
    assert_eq!(
        between(&[A], &[A, &second]),
        ["changes: upstreams \"a2\" added (https://api.anthropic.com/v1)"]
    );
    let elsewhere = format!("{A}\nbase_url = \"https://api.anthropic.example\"");
    assert_eq!(
        between(&[A], &[&elsewhere]),
        [
            "widens: upstreams \"a\": requests go to a new address, api.anthropic.example",
            "changes: upstreams \"a\" base_url: https://api.anthropic.com/v1 -> \
             https://api.anthropic.example/v1",
        ]
    );
    // An entry that moves to the other API takes its models along.
    let moved = "provider = \"openai\"\nid = \"b\"\nprovider_key = { env = \"B\" }\n\
                 base_url = \"https://bedrock-mantle.us-east-1.api.aws/v1\"";
    assert_eq!(
        between(&[A, &b], &[A, moved]),
        [
            "widens: the OpenAI API: any model is now served",
            "changes: upstreams \"b\" provider: bedrock -> openai",
            "changes: upstreams \"b\" base_url: \
             https://bedrock-mantle.us-east-1.api.aws/anthropic/v1 -> \
             https://bedrock-mantle.us-east-1.api.aws/v1",
            "changes: upstreams \"b\" model_prefix: anthropic. -> none",
        ]
    );
}

#[test]
fn every_setting_that_differs_is_listed() {
    for (line, change) in [
        ("weight = 3", "weight: 1 -> 3"),
        (
            "workspace_id = \"wrkspc_1\"",
            "workspace_id: none -> wrkspc_1",
        ),
        ("ca_file = \"ca.pem\"", "ca_file: none -> ca.pem"),
        ("connect_timeout = \"5s\"", "connect_timeout: 10s -> 5s"),
        (
            "response_header_timeout = \"5m\"",
            "response_header_timeout: 10m -> 5m",
        ),
        (
            "stream_idle_timeout = \"90s\"",
            "stream_idle_timeout: 2m -> 90s",
        ),
        ("http_version = \"1.1\"", "http_version: auto -> 1.1"),
        ("model_prefix = \"x/\"", "model_prefix: none -> x/"),
    ] {
        assert_eq!(
            between(&[A], &[&format!("{A}\n{line}")]),
            [format!("changes: upstreams \"a\" {change}")]
        );
    }
    let second = A.replace("\"a\"", "\"a2\"");
    assert_eq!(
        between(&[A, &second], &[A, &format!("{second}\nstandby = true")]),
        ["changes: upstreams \"a2\" standby: false -> true"]
    );
    for (key, change) in [
        ("{ env = \"OTHER\" }", "$A -> $OTHER"),
        ("{ file = \"a.key\" }", "$A -> a.key"),
    ] {
        assert_eq!(
            between(&[A], &[&A.replace("{ env = \"A\" }", key)]),
            [format!("changes: upstreams \"a\" provider_key: {change}")]
        );
    }

    let with =
        |section: &str| Config::from_toml_str(&format!("{section}\n[[upstreams]]\n{A}\n")).unwrap();
    let plain = with("");
    for (section, line) in [
        (
            "[server]\nmax_concurrent_requests = 5",
            "changes: server.max_concurrent_requests: 10000 -> 5",
        ),
        (
            "[server]\nmax_request_body_bytes = 5",
            "changes: server.max_request_body_bytes: 33554432 -> 5",
        ),
        (
            "[server]\ndrain_delay = \"5s\"",
            "changes: server.drain_delay: 0s -> 5s",
        ),
        (
            "[server]\nshutdown_grace = \"5s\"",
            "changes: server.shutdown_grace: 30s -> 5s",
        ),
        (
            "[[aliases]]\nname = \"coding\"\nmodel = \"claude-opus-5-5\"",
            "changes: [[aliases]]",
        ),
        (
            "[pricing]\nversion = \"1\"\n[[pricing.prices]]\nmodels = [\"claude-*\"]\n\
             input = \"1\"\noutput = \"5\"",
            "changes: [pricing]",
        ),
        (
            "[discovery]\nmodels = [{ id = \"claude-opus-5-5\" }]",
            "changes: [discovery]",
        ),
        (
            "[cache_diagnostics]\nhash_key = { env = \"H\" }",
            "changes: [cache_diagnostics]",
        ),
        (
            "[upgrade_check]\ntargets = [\"claude-opus-5-5\"]",
            "changes: [upgrade_check]",
        ),
    ] {
        let diff = policy_diff(&plain, &with(section));
        assert_eq!(
            diff.report(),
            format!("{line}\nresult: no access widened\n")
        );
    }

    // A collector sees who sent what, though no prompts.
    let collector = |host: &str, rest: &str| {
        with(&format!(
            "[telemetry]\notlp_endpoint = \"https://{host}\"\n{rest}"
        ))
    };
    let old = collector("otel.example", "");
    let new_address = "widens: [telemetry]: records go to a new address, otel.example\n\
                       changes: [telemetry]\nresult: access widened (1)\n";
    assert_eq!(policy_diff(&plain, &old).report(), new_address);
    assert_eq!(
        policy_diff(&collector("other.example", ""), &old).report(),
        new_address
    );
    assert_eq!(
        policy_diff(&old, &collector("otel.example", "service_name = \"x\"")).report(),
        "changes: [telemetry]\nresult: no access widened\n"
    );
    assert!(!policy_diff(&old, &plain).widens());
}

/// Which upstream serves a model only changes; a model that none served
/// before widens.
#[test]
fn a_model_that_no_upstream_served_widens() {
    let entry = |id: &str, models: &str| {
        let entry = A.replace("\"a\"", &format!("{id:?}"));
        format!("{entry}\nmodels = [{models}]")
    };
    let claude = entry("a", "\"claude-*\"");
    let both = entry("a", "\"claude-*\", \"glm-5\"");
    assert_eq!(
        between(&[&claude], &[&both]),
        [
            "widens: the Anthropic API: glm-5 is now served",
            "changes: upstreams \"a\" models: claude-* -> claude-*, glm-5",
        ]
    );
    assert_eq!(
        between(&[&claude], &[A]),
        [
            "widens: the Anthropic API: any other model is now served",
            "changes: upstreams \"a\" models: claude-* -> those no other lists",
        ]
    );
    assert_eq!(
        between(&[&claude], &[&entry("a", "\"claude-opus-*\"")]),
        [
            "narrows: the Anthropic API: claude-* is no longer served",
            "changes: upstreams \"a\" models: claude-* -> claude-opus-*",
        ]
    );
    let other = entry("b", "\"claude-*\"");
    assert_eq!(
        between(&[A], &[A, &other]),
        ["changes: upstreams \"b\" added (https://api.anthropic.com/v1)"]
    );
    // A model that moves to another upstream.
    assert_eq!(
        between(
            &[&both, &other],
            &[&claude, &entry("b", "\"claude-*\", \"glm-5\"")]
        ),
        [
            "changes: upstreams \"a\" models: claude-*, glm-5 -> claude-*",
            "changes: upstreams \"b\" models: claude-* -> claude-*, glm-5",
        ]
    );
}

#[test]
fn exposure_and_new_routes_widen() {
    let auth = own("", "");
    let inside = config("10.0.0.5:8080", Some(&auth), "");
    let everywhere = config("0.0.0.0:8080", Some(&auth), "");
    assert!(
        policy_diff(&inside, &everywhere)
            .report()
            .contains("widens: server.listen: 10.0.0.5:8080 -> 0.0.0.0:8080, on every interface")
    );
    let local = config("127.0.0.1:8080", Some(&auth), "");
    assert!(
        policy_diff(&everywhere, &local).report().contains(
            "narrows: server.listen: 0.0.0.0:8080 -> 127.0.0.1:8080, on this machine only"
        )
    );
    let openai = "provider = \"openai\"\nprovider_key = { env = \"O\" }";
    assert_eq!(
        between(&[A], &[A, openai]),
        [
            "widens: the OpenAI API: any model is now served",
            "widens: upstreams \"openai\": requests go to a new address, api.openai.com",
            "changes: upstreams \"openai\" added (https://api.openai.com/v1)",
        ]
    );
    assert_eq!(
        between(&[A, openai], &[A]),
        [
            "narrows: the OpenAI API: any model is no longer served",
            "changes: upstreams \"openai\" removed",
        ]
    );
}

/// Whoever calls spends the operator's money, whatever the entry is called.
#[test]
fn the_gateways_key_where_callers_brought_their_own_widens() {
    let forwarded = "provider = \"anthropic\"\nid = \"a\"\nforward_caller_credential = true";
    assert_eq!(
        between(&[forwarded], &[A]),
        [
            "widens: the Anthropic API: any model now uses the gateway's key, where callers \
             brought their own",
            "changes: upstreams \"a\" provider_key: the caller's own -> $A",
        ]
    );
    assert_eq!(
        between(&[A], &[forwarded]),
        [
            "narrows: the Anthropic API: any model now needs the caller's own credential",
            "changes: upstreams \"a\" provider_key: $A -> the caller's own",
        ]
    );
    let renamed = A.replace("\"a\"", "\"main\"");
    assert_eq!(
        between(&[forwarded], &[&renamed]).first().unwrap(),
        "widens: the Anthropic API: any model now uses the gateway's key, where callers \
         brought their own"
    );
    // Claude's models move from the callers' own logins to an entry that has
    // been there all along.
    let claude = format!("{forwarded}\nmodels = [\"claude-*\"]");
    let rest = "provider = \"anthropic\"\nid = \"rest\"\nprovider_key = { env = \"R\" }";
    assert_eq!(
        between(&[&claude, rest], &[rest]),
        [
            "widens: the Anthropic API: claude-* now uses the gateway's key, where callers \
             brought their own",
            "changes: upstreams \"a\" removed",
        ]
    );
}

#[test]
fn a_key_set_compares_by_its_keys() {
    use wye_testkit::jwt::{IdpKey, jwks};

    let (a, b, c) = (IdpKey::ed25519(), IdpKey::ed25519(), IdpKey::ed25519());
    let dir = wye_testkit::TempDir::new("policy-diff");
    let side = |name: &str, keys: &[(&IdpKey, &str)]| {
        let at = dir.join(name);
        std::fs::create_dir_all(&at).unwrap();
        std::fs::write(at.join("idp.jwks"), jwks(keys)).unwrap();
        at
    };
    let issuer = "[[auth.identity_providers]]\nissuer = \"https://idp.example\"\naudience = \"wye\"\n\
                  algorithm = \"EdDSA\"\njwks_file = \"idp.jwks\"\n";
    let config = config("127.0.0.1:8080", Some(issuer), "");
    let old = side("old", &[(&a, "a")]);
    let added = side("added", &[(&a, "a"), (&b, "b")]);
    let replaced = side("replaced", &[(&c, "a")]);

    let mut diff = policy_diff(&config, &config);
    diff.key_sets(&config, &old, &config, &added).unwrap();
    assert!(
        diff.report().contains(
            "widens: [[auth.identity_providers]] https://idp.example: key b newly trusted"
        ),
        "{}",
        diff.report()
    );
    let mut diff = policy_diff(&config, &config);
    diff.key_sets(&config, &old, &config, &replaced).unwrap();
    let report = diff.report();
    assert!(report.contains("key a newly trusted"), "{report}");
    assert!(
        report.contains(
            "narrows: [[auth.identity_providers]] https://idp.example: key a no longer trusted"
        ),
        "{report}"
    );
    let mut diff = policy_diff(&config, &config);
    diff.key_sets(&config, &old, &config, &old).unwrap();
    assert!(!diff.widens());
}
