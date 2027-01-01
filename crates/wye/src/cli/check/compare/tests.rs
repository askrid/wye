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

/// `limits` for every caller, and these tokens: a name, and limits of its own.
/// Whoever has the token is known by it, so it's made from the name's first
/// letter.
fn tokens(limits: &str, tokens: &[(&str, &str)]) -> String {
    let mut auth = format!("{limits}\n");
    for (name, limits) in tokens {
        let hash = token::hash(&name[..1]);
        auth.push_str(&format!(
            "[[auth.tokens]]\nname = \"{name}\"\nsha256 = \"{hash}\"\n{limits}\n"
        ));
    }
    auth
}

/// `limits`, and one token without its own.
fn own(limits: &str) -> String {
    tokens(limits, &[("alice", "")])
}

#[test]
fn narrowing_a_model_list_is_not_widening_and_a_new_model_is() {
    let old = config("127.0.0.1:8080", Some(&own(r#"models = ["claude-*"]"#)), "");
    let narrower = config(
        "127.0.0.1:8080",
        Some(&own(r#"models = ["claude-opus-*", "claude-haiku-5-5"]"#)),
        "",
    );
    let diff = compare(&old, &narrower);
    assert!(!diff.widens(), "{}", diff.report());
    assert!(
        diff.report()
            .contains("narrows: [auth] models: claude-* no longer allowed"),
        "{}",
        diff.report()
    );

    let diff = compare(&narrower, &old);
    assert!(diff.widens());
    assert!(
        diff.report()
            .contains("widens: [auth] models: claude-* newly allowed"),
        "{}",
        diff.report()
    );

    let unlimited = config("127.0.0.1:8080", Some(&own("")), "");
    let report = compare(&old, &unlimited).report();
    assert!(
        report.contains("widens: [auth] models: every model allowed"),
        "{report}"
    );

    let diff = compare(&old, &old);
    assert!(!diff.widens());
    assert_eq!(diff.report(), "result: no access widened\n");
}

/// The lines about a change from one `[auth]` to another, and the result.
fn between_auths(old: &str, new: &str) -> String {
    let config = |auth| config("127.0.0.1:8080", Some(auth), "");
    compare(&config(old), &config(new)).report()
}

#[test]
fn tokens_compare_by_their_hash() {
    let old = tokens(
        "max_output_tokens = 32000",
        &[
            ("alice", ""),
            ("bob", "models = [\"claude-*\"]\nmax_output_tokens = 100"),
            ("carol", ""),
        ],
    );
    let new = tokens(
        "max_output_tokens = 64000",
        &[
            ("dave", ""),
            ("bob", "models = [\"claude-haiku-*\"]"),
            ("anna", "max_output_tokens = 5"),
        ],
    );
    assert_eq!(
        between_auths(&old, &new),
        "widens: [auth] max_output_tokens: 32000 -> 64000\n\
         widens: [[auth.tokens]] dave: a new token\n\
         widens: [[auth.tokens]] bob max_output_tokens: 100 -> no limit\n\
         narrows: [[auth.tokens]] bob models: claude-* no longer allowed\n\
         narrows: [[auth.tokens]] anna max_output_tokens: no limit -> 5\n\
         narrows: [[auth.tokens]] carol: token deleted\n\
         changes: [[auth.tokens]] anna: the token was alice's\n\
         result: access widened (3)\n"
    );
    // Their order means nothing.
    let same = |names: [&str; 2]| tokens("", &names.map(|name| (name, "")));
    assert_eq!(
        between_auths(&same(["alice", "bob"]), &same(["bob", "alice"])),
        "result: no access widened\n"
    );
}

#[test]
fn a_token_that_works_for_longer_widens() {
    let alice = |expires: &str| tokens("", &[("alice", expires)]);
    let never = alice("");
    let [april, may] = ["04", "05"].map(|month| alice(&format!("expires = 2027-{month}-01")));
    const APRIL: &str = "2027-04-01 00:00:00 UTC";
    const MAY: &str = "2027-05-01 00:00:00 UTC";
    for (old, new, effect, ends) in [
        (&never, &april, "narrows", ["never", APRIL]),
        (&may, &april, "narrows", [MAY, APRIL]),
        (&april, &may, "widens", [APRIL, MAY]),
        (&may, &never, "widens", [MAY, "never"]),
    ] {
        let line = format!(
            "{effect}: [[auth.tokens]] alice expires: {}\n",
            ends.join(" -> ")
        );
        let report = between_auths(old, new);
        assert!(report.starts_with(&line), "{report}");
        assert_eq!(report.lines().count(), 2, "{report}");
    }
}

#[test]
fn more_exposure_and_no_tokens_widen() {
    let old = config("127.0.0.1:8080", Some(&own("")), "");
    let new = config("0.0.0.0:8080", Some(&own("")), "");
    let report = compare(&old, &new).report();
    assert!(
        report.contains(
            "widens: server.listen: 127.0.0.1:8080 -> 0.0.0.0:8080, reachable beyond this machine"
        ),
        "{report}"
    );

    let open = config("127.0.0.1:8080", None, "");
    let report = compare(&old, &open).report();
    assert!(
        report.contains("widens: [auth] removed: no gateway token is required"),
        "{report}"
    );
}

#[test]
fn https_given_up_widens() {
    let with = |lines: &str| Config::from_toml_str(&format!("[server]\n{lines}")).unwrap();
    let files = |name| {
        with(&format!(
            "cert_file = \"{name}.pem\"\nkey_file = \"{name}.key\"\n"
        ))
    };
    let report = |old, new| compare(&old, &new).report();
    assert_eq!(
        report(files("cert"), with("")),
        "widens: server.cert_file removed: other machines may use plain HTTP\n\
         result: access widened (1)\n"
    );
    assert_eq!(
        report(with(""), files("cert")),
        "narrows: server.cert_file added: other machines need HTTPS\n\
         result: no access widened\n"
    );
    assert_eq!(
        report(files("cert"), files("new")),
        "changes: server.cert_file: cert.pem -> new.pem\n\
         changes: server.key_file: cert.key -> new.key\n\
         result: no access widened\n"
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
    let report = compare(&old, &new).report();
    for line in [
        "widens: [[auth.identity_providers]] https://idp.example grant groups=eng: claude-opus-* newly allowed",
        "widens: [[auth.identity_providers]] https://idp.example grant groups=ops: claude-haiku-* newly allowed",
    ] {
        assert!(report.contains(line), "{line}\n{report}");
    }
    let ungranted = config("127.0.0.1:8080", Some(&issuer("")), "");
    let report = compare(&old, &ungranted).report();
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
    let report = compare(&old, &other).report();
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
    let diff = compare(&upstream_entries(old), &upstream_entries(new));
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
    let command = |line: &str| A.replace("env = \"A\"", &format!("command = \"{line}\""));
    assert_eq!(
        between(&[&command("echo one")], &[&command("echo two")]),
        ["changes: upstreams \"a\" provider_key: a command -> another command"]
    );
    assert_eq!(
        between(&[&command("echo one")], &[&command("echo one")]),
        [""; 0]
    );
    // Neither is a header's value shown.
    let headers = |lines: &str| format!("{A}\nheaders = {{ {lines} }}");
    let old = headers("x-kept = \"a\", x-next = \"sk-SECRET\", x-old = \"a\"");
    let new = headers("X-Kept = \"a\", x-next = { env = \"NEXT\" }, x-new = \"sk-SECRET\"");
    assert_eq!(
        between(&[&old], &[&new]),
        [
            "changes: upstreams \"a\" headers: x-next changed",
            "changes: upstreams \"a\" headers: x-old removed",
            "changes: upstreams \"a\" headers: x-new added",
        ]
    );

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
            "[upgrade_check]\ntargets = [\"claude-opus-5-5\"]",
            "changes: [upgrade_check]",
        ),
    ] {
        let diff = compare(&plain, &with(section));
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
    assert_eq!(compare(&plain, &old).report(), new_address);
    assert_eq!(
        compare(&collector("other.example", ""), &old).report(),
        new_address
    );
    assert_eq!(
        compare(&old, &collector("otel.example", "service_name = \"x\"")).report(),
        "changes: [telemetry]\nresult: no access widened\n"
    );
    assert!(!compare(&old, &plain).widens());

    // Whoever reaches the address sees the metrics, without a token.
    let prometheus = |port: u16| {
        with(&format!(
            "[telemetry]\nprometheus_listen = \"127.0.0.1:{port}\""
        ))
    };
    let new_address = "widens: [telemetry]: the metrics can be read at a new address, \
                       127.0.0.1:9931\nchanges: [telemetry]\nresult: access widened (1)\n";
    for old in [&plain, &prometheus(9932)] {
        assert_eq!(compare(old, &prometheus(9931)).report(), new_address);
    }
    assert!(!compare(&prometheus(9931), &prometheus(9931)).widens());
    assert!(!compare(&prometheus(9931), &plain).widens());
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
    let auth = own("");
    let inside = config("10.0.0.5:8080", Some(&auth), "");
    let everywhere = config("0.0.0.0:8080", Some(&auth), "");
    assert!(
        compare(&inside, &everywhere)
            .report()
            .contains("widens: server.listen: 10.0.0.5:8080 -> 0.0.0.0:8080, on every interface")
    );
    let local = config("127.0.0.1:8080", Some(&auth), "");
    assert!(
        compare(&everywhere, &local).report().contains(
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
    let forwarded = "provider = \"anthropic\"\nid = \"a\"\nprovider_key = \"caller\"";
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

/// Whichever way it changes, there may be keys that nobody has looked at.
#[test]
fn keys_from_another_place_are_newly_trusted() {
    let issuer = |more: &str| {
        let issuer = "[[auth.identity_providers]]\nissuer = \"https://idp.example\"\n\
                      audience = \"wye\"\n";
        config("127.0.0.1:8080", Some(&format!("{issuer}{more}")), "")
    };
    let in_file = issuer("jwks_file = \"idp.jwks\"\n");
    let published = issuer("");
    for (old, new, line) in [
        (
            &in_file,
            &published,
            "every key it publishes is trusted, not only those in a file",
        ),
        (
            &published,
            &in_file,
            "the keys in jwks_file are trusted, not those it publishes",
        ),
    ] {
        let mut diff = compare(old, new);
        // The file isn't read, since there's nothing to compare it with.
        let nowhere = Path::new("/nonexistent-wye-dir");
        diff.key_sets(old, nowhere, new, nowhere).unwrap();
        let expected = format!("widens: [[auth.identity_providers]] https://idp.example: {line}\n");
        assert!(diff.report().starts_with(&expected), "{}", diff.report());
    }
    assert!(!compare(&published, &published).widens());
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

    let mut diff = compare(&config, &config);
    diff.key_sets(&config, &old, &config, &added).unwrap();
    assert!(
        diff.report().contains(
            "widens: [[auth.identity_providers]] https://idp.example: key b newly trusted"
        ),
        "{}",
        diff.report()
    );
    let mut diff = compare(&config, &config);
    diff.key_sets(&config, &old, &config, &replaced).unwrap();
    let report = diff.report();
    assert!(report.contains("key a newly trusted"), "{report}");
    assert!(
        report.contains(
            "narrows: [[auth.identity_providers]] https://idp.example: key a no longer trusted"
        ),
        "{report}"
    );
    let mut diff = compare(&config, &config);
    diff.key_sets(&config, &old, &config, &old).unwrap();
    assert!(!diff.widens());
}
