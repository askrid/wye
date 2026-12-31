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

#[test]
fn routes_are_reported_without_widening() {
    let route = |extra: &str| {
        Config::from_toml_str(&format!(
            "[server]\nlisten = \"127.0.0.1:8080\"\n\
             [[upstreams]]\nprovider = \"anthropic\"\nid = \"a\"\nprovider_key = {{ env = \"A\" }}\n{extra}"
        ))
        .unwrap()
    };
    let old = route("");
    let new = route(
        "[[upstreams]]\nid = \"bedrock\"\nprovider = \"bedrock\"\n\
         base_url = \"https://bedrock-mantle.us-east-1.api.aws/anthropic\"\nprovider_key = { env = \"B\" }\n",
    );
    let diff = policy_diff(&old, &new);
    assert!(!diff.widens());
    assert!(
        diff.report().contains(
            "changes: upstreams \"bedrock\" added (https://bedrock-mantle.us-east-1.api.aws/anthropic/v1)"
        ),
        "{}",
        diff.report()
    );
    assert!(
        policy_diff(&new, &old)
            .report()
            .contains("changes: upstreams \"bedrock\" removed")
    );
    // A new provider moves an upstream to its route, and a standby is
    // listed: neither changes who may send requests.
    let moved = route(
        "[[upstreams]]\nid = \"bedrock\"\nprovider = \"openai\"\nstandby = false\n\
         base_url = \"https://bedrock-mantle.us-east-1.api.aws/v1\"\nprovider_key = { env = \"B\" }\n",
    );
    let report = policy_diff(&new, &moved).report();
    assert!(
        report.contains(
            "changes: upstreams \"bedrock\": provider bedrock -> openai, from the Anthropic \
             API to the OpenAI API"
        ),
        "{report}"
    );
    assert!(
        report.contains(
            "changes: upstreams \"bedrock\": \
             https://bedrock-mantle.us-east-1.api.aws/anthropic/v1 -> \
             https://bedrock-mantle.us-east-1.api.aws/v1"
        ),
        "{report}"
    );
    let standby = route(
        "[[upstreams]]\nid = \"bedrock\"\nprovider = \"bedrock\"\nstandby = true\n\
         model_prefix = \"us.anthropic.\"\nbase_url = \"https://bedrock-mantle.us-east-1.api.aws/anthropic\"\nprovider_key = { env = \"B\" }\n",
    );
    let diff = policy_diff(&new, &standby);
    assert!(!diff.widens());
    for line in [
        "changes: upstreams \"bedrock\": now standby",
        "changes: upstreams \"bedrock\" model_prefix: anthropic. -> us.anthropic.",
    ] {
        assert!(diff.report().contains(line), "{line}\n{}", diff.report());
    }
    assert!(
        policy_diff(&standby, &new)
            .report()
            .contains("changes: upstreams \"bedrock\": no longer standby")
    );
}

/// Which upstream serves a model only changes; a model that none served
/// before widens.
#[test]
fn a_model_that_no_upstream_served_widens() {
    let lists = |models: &[&str]| {
        let entry = |(i, models): (usize, &&str)| {
            format!(
                "[[upstreams]]\nprovider = \"anthropic\"\nid = \"u{i}\"\n{models}\n\
                 provider_key = {{ env = \"K\" }}\n"
            )
        };
        let entries: String = models.iter().enumerate().map(entry).collect();
        Config::from_toml_str(&entries).unwrap()
    };
    let claude = "models = [\"claude-*\"]";
    let both = "models = [\"claude-*\", \"glm-5\"]";
    let report = |old: &[&str], new: &[&str]| policy_diff(&lists(old), &lists(new)).report();
    assert_eq!(
        report(&[claude], &[both]),
        "widens: requests of the Anthropic API: glm-5 newly allowed\n\
         changes: upstreams \"u0\" models: claude-* -> claude-*, glm-5\n\
         result: access widened (1)\n"
    );
    assert_eq!(
        report(&[claude], &[""]),
        "widens: requests of the Anthropic API: every model allowed\n\
         changes: upstreams \"u0\" models: claude-* -> those no other lists\n\
         result: access widened (1)\n"
    );
    assert_eq!(
        report(&[""], &["", claude]),
        "changes: upstreams \"u1\" added (https://api.anthropic.com/v1) for claude-*\n\
         result: no access widened\n"
    );
    // A model that moves to another upstream is no wider.
    assert_eq!(
        report(&[both, claude], &[claude, both]),
        "changes: upstreams \"u0\" models: claude-*, glm-5 -> claude-*\n\
         changes: upstreams \"u1\" models: claude-* -> claude-*, glm-5\n\
         result: no access widened\n"
    );
}

#[test]
fn exposure_new_routes_and_the_operators_key_widen() {
    let auth = own("", "");
    let inside = config("10.0.0.5:8080", Some(&auth), "");
    let everywhere = config("0.0.0.0:8080", Some(&auth), "");
    assert!(
        policy_diff(&inside, &everywhere)
            .report()
            .contains("widens: server.listen: 10.0.0.5:8080 -> 0.0.0.0:8080, on every interface")
    );

    let anthropic = config("127.0.0.1:8080", None, "");
    let both = config(
        "127.0.0.1:8080",
        None,
        "[[upstreams]]\nprovider = \"openai\"\nprovider_key = { env = \"O\" }\n",
    );
    let report = policy_diff(&anthropic, &both).report();
    assert!(
        report.contains("widens: requests of the OpenAI API now reach a provider"),
        "{report}"
    );
    let report = policy_diff(&both, &anthropic).report();
    assert!(
        report.contains("narrows: requests of the OpenAI API are no longer served"),
        "{report}"
    );

    let upstream = |credential: &str| {
        Config::from_toml_str(&format!(
            "[server]\nlisten = \"127.0.0.1:8080\"\n\
             [[upstreams]]\nprovider = \"anthropic\"\n{credential}\n"
        ))
        .unwrap()
    };
    let forwarded = upstream("forward_caller_credential = true");
    let keyed = upstream("provider_key = { env = \"K\" }");
    let report = policy_diff(&forwarded, &keyed).report();
    assert!(
        report.contains(
            "widens: upstreams \"anthropic\" sends a provider key, where callers brought their own"
        ),
        "{report}"
    );
    assert!(!policy_diff(&keyed, &forwarded).widens());
    let report = policy_diff(&keyed, &upstream("provider_key = { env = \"OTHER\" }")).report();
    assert!(
        report.contains("changes: upstreams \"anthropic\" provider key: $K -> $OTHER"),
        "{report}"
    );
    let report = policy_diff(
        &keyed,
        &upstream("provider_key = { file = \"anthropic.key\" }"),
    )
    .report();
    assert!(
        report.contains("changes: upstreams \"anthropic\" provider key: $K -> anthropic.key"),
        "{report}"
    );
    assert!(!policy_diff(&keyed, &upstream("provider_key = { env = \"K\" }")).widens());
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
