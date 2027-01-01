//! `[[upstreams]]`: providers, the routes they make, and their validation.

use super::*;

fn parse_upstreams(upstreams: &str) -> Result<Config, ConfigError> {
    Config::from_toml_str(upstreams)
}

const ACCOUNT: &str = "provider = \"anthropic\"\nprovider_key = { env = \"K\" }\n";
const OPENAI: &str = "provider = \"openai\"\nprovider_key = { env = \"O\" }\n";

#[test]
fn upstreams_parse_with_ids_and_weights() {
    let config = parse_upstreams(&format!(
        "[[upstreams]]\nid = \"team-a\"\nweight = 3\n{ACCOUNT}\
         [[upstreams]]\nid = \"team-b\"\nprovider = \"anthropic\"\n\
         provider_key = {{ file = \"b.key\" }}\n"
    ))
    .unwrap();
    let upstreams = anthropic(&config).upstreams();
    assert_eq!(upstreams.len(), 2);
    assert_eq!(&*upstreams[0].id, "team-a");
    assert_eq!(upstreams[0].weight, 3);
    assert_eq!(&*upstreams[1].id, "team-b");
    assert_eq!(upstreams[1].weight, 1);
    assert!(!upstreams[1].standby);
    assert_eq!(
        upstreams[1].provider_key,
        ProviderKey::Secret(Secret::File("b.key".into()))
    );
    // Without an id, an upstream is named by its provider; it may still
    // have one.
    let alone = parse(ACCOUNT).unwrap();
    assert_eq!(&*anthropic(&alone).upstreams()[0].id, "anthropic");
    let named = parse(&format!("id = \"a\"\n{ACCOUNT}")).unwrap();
    assert_eq!(&*anthropic(&named).upstreams()[0].id, "a");
}

#[test]
fn the_provider_decides_the_route() {
    let bedrock = "provider = \"bedrock\"\n\
                   base_url = \"https://bedrock-mantle.us-east-1.api.aws/anthropic\"\n\
                   provider_key = { env = \"B\" }\n";
    // Entries of both routes, interleaved: each route keeps config order.
    let config = parse_upstreams(&format!(
        "[[upstreams]]\nid = \"oa-1\"\n{OPENAI}[[upstreams]]\n{ACCOUNT}\
         [[upstreams]]\nid = \"oa-2\"\n{OPENAI}[[upstreams]]\n{bedrock}"
    ))
    .unwrap();
    fn ids(route: &Route) -> Vec<&str> {
        route.upstreams().iter().map(|u| &*u.id).collect()
    }
    assert_eq!(ids(anthropic(&config)), ["anthropic", "bedrock"]);
    assert_eq!(
        ids(config.routes.openai.as_ref().unwrap()),
        ["oa-1", "oa-2"]
    );
    for (provider, route) in [
        (Provider::Anthropic, RouteId::Anthropic),
        (Provider::ClaudePlatformAws, RouteId::Anthropic),
        (Provider::Bedrock, RouteId::Anthropic),
        (Provider::Vertex, RouteId::Anthropic),
        (Provider::OpenAi, RouteId::OpenAi),
    ] {
        assert_eq!(provider.route(), route);
        assert_eq!(Provider::parse(provider.as_str()), Some(provider));
    }
    assert_eq!(Provider::parse("azure"), None);
}

#[test]
fn an_upstream_without_an_id_has_its_providers_name() {
    let bedrock = "provider = \"bedrock\"\n\
                   base_url = \"https://bedrock-mantle.us-east-1.api.aws/anthropic\"\n\
                   provider_key = { env = \"B\" }\n";
    let mixed = parse_upstreams(&format!(
        "[[upstreams]]\n{ACCOUNT}[[upstreams]]\n{bedrock}[[upstreams]]\n{OPENAI}"
    ))
    .unwrap();
    let ids: Vec<&str> = mixed.routes.upstreams().map(|u| &*u.id).collect();
    assert_eq!(ids, ["anthropic", "bedrock", "openai"]);
    let two = |first: &str, second: &str| {
        let result = parse_upstreams(&format!("[[upstreams]]\n{first}[[upstreams]]\n{second}"));
        result.map(|_| ()).map_err(|e| e.to_string())
    };
    // One of a provider's entries can go without.
    let named = format!("id = \"b\"\n{ACCOUNT}");
    assert_eq!(two(ACCOUNT, &named), Ok(()));
    // A name is taken once, in either route, whether written or not.
    let takes = |id: &str| format!("id = \"{id}\"\n{ACCOUNT}");
    for (id, first, second) in [
        ("anthropic", ACCOUNT.to_owned(), ACCOUNT),
        ("anthropic", takes("anthropic"), ACCOUNT),
        ("bedrock", takes("bedrock"), bedrock),
        ("openai", takes("openai"), OPENAI),
    ] {
        let taken = format!(
            "upstreams \"{id}\": two entries have this id: give each its own (without one, an \
             entry has its provider's name)"
        );
        assert_eq!(two(&first, second), Err(taken));
    }
}

/// It decides the API an entry serves, so none is assumed.
#[test]
fn every_entry_names_its_provider() {
    // An entry whose provider is wrong is named by what it wrote.
    let wrong = parse_upstreams("[[upstreams]]\nprovider = \"groq\"\n").unwrap_err();
    assert_eq!(
        wrong.to_string(),
        "upstreams \"groq\": provider must be \"anthropic\", \"claude-platform-aws\", \
         \"bedrock\", \"vertex\" or \"openai\"; another service that speaks the API of \
         Anthropic or OpenAI is \"anthropic\" or \"openai\" with a base_url"
    );
    // Without a provider, by its id or its place.
    let missing = |entry: &str| {
        parse_upstreams(&format!("[[upstreams]]\n{OPENAI}{entry}"))
            .unwrap_err()
            .to_string()
    };
    let add = "set provider to \"anthropic\", \"claude-platform-aws\", \"bedrock\", \
               \"vertex\" or \"openai\" (an entry without one was \"anthropic\" until Wye 0.2)";
    assert_eq!(
        missing("[[upstreams]]\nprovider_key = \"caller\"\n"),
        format!("upstreams \"#2\": {add}")
    );
    assert_eq!(
        missing("[[upstreams]]\nid = \"mine\"\n"),
        format!("upstreams \"mine\": {add}")
    );
}

#[test]
fn anthropic_and_openai_need_no_base_url_and_regional_providers_do() {
    let config = parse_upstreams(&format!(
        "[[upstreams]]\n{FORWARDING}[[upstreams]]\n{OPENAI}"
    ))
    .unwrap();
    let urls: Vec<String> = config.routes.upstreams().map(|u| u.api_url()).collect();
    assert_eq!(
        urls,
        ["https://api.anthropic.com/v1", "https://api.openai.com/v1"]
    );
    for (provider, extra, why) in [
        ("bedrock", "", "a Bedrock URL names its region"),
        (
            "claude-platform-aws",
            "workspace_id = \"wrkspc_1\"\n",
            "a Claude Platform on AWS URL names its region",
        ),
        ("vertex", "", "a Vertex AI URL ends in its project"),
    ] {
        let err = parse_upstreams(&format!(
            "[[upstreams]]\nprovider = \"{provider}\"\n{extra}\
             provider_key = {{ env = \"K\" }}\n"
        ))
        .unwrap_err()
        .to_string();
        assert!(
            err.starts_with(&format!("upstreams \"{provider}\": set base_url: {why}")),
            "{err}"
        );
    }
}

#[test]
fn upstreams_are_validated() {
    let entry = |extra: &str| format!("[[upstreams]]\n{extra}\n{ACCOUNT}");
    let rejected = [
        (entry("id = \"a b\""), "letters, digits"),
        (entry("id = \"\""), "letters, digits"),
        (
            entry("id = \"a\"") + &format!("[[upstreams]]\nid = \"a\"\n{OPENAI}"),
            "upstreams \"a\": two entries have this id",
        ),
        (entry("id = \"a\"\nweight = 0"), "between 1 and 1000"),
        (entry("id = \"a\"\nweight = 1001"), "between 1 and 1000"),
        (
            entry("id = \"a\"\nselect = \"ordered\""),
            "unknown field `select`",
        ),
        (
            entry("models = []"),
            "upstreams \"anthropic\": models must not be empty; without it an entry serves the \
             models no other lists",
        ),
        (
            entry("models = [\"claude-*\", \"a*b\"]"),
            "upstreams \"anthropic\": models: a model is a name or a prefix ending in *",
        ),
        (
            entry("id = \"a\"\nweight = 0").replace("id = \"a\"\n", ""),
            "upstreams \"anthropic\": weight must be between 1 and 1000",
        ),
        (
            entry("id = \"a\"").replace(
                "provider_key = { env = \"K\" }",
                "provider_key = { env = \"1K\" }",
            ),
            "upstreams \"a\": provider_key: env must be the name of",
        ),
        (
            entry("id = \"a\"\nbase_url = \"http://x.example\""),
            "upstreams \"a\": base_url: plain http",
        ),
        (
            // One key per upstream: a second is a duplicate.
            entry("id = \"a\"\nprovider_key = { file = \"k\" }") + &entry("id = \"b\""),
            "duplicate key",
        ),
        (
            // Without a key, the first passes the caller's own on.
            "[[upstreams]]\nid = \"a\"\nprovider = \"anthropic\"\n".to_owned()
                + &entry("id = \"b\""),
            "upstreams \"a\": an entry that sends the caller's login or key can't share a model",
        ),
        (
            entry("id = \"a\"\nconnect_timeout = \"0s\""),
            "upstreams \"a\": connect_timeout must be greater than zero",
        ),
    ];
    for (upstreams, expected) in rejected {
        let err = parse_upstreams(&upstreams)
            .map(|_| ())
            .unwrap_err()
            .to_string();
        assert!(err.contains(expected), "{upstreams:?}: {err}");
    }
}

/// The limit is per route: 16 Anthropic upstreams beside an OpenAI one are
/// fine, 17 are not.
#[test]
fn a_route_takes_at_most_16_upstreams() {
    let entry = |i: usize| format!("[[upstreams]]\nid = \"a{i}\"\n{ACCOUNT}");
    let sixteen: String = (0..16).map(entry).collect();
    let config = parse_upstreams(&format!("{sixteen}[[upstreams]]\n{OPENAI}")).unwrap();
    assert_eq!(anthropic(&config).upstreams().len(), 16);
    let err = parse_upstreams(&format!("{sixteen}{}", entry(16))).unwrap_err();
    assert_eq!(
        err.to_string(),
        "upstreams: the Anthropic API takes at most 16 upstreams"
    );
}

#[test]
fn a_standby_takes_no_weight_and_a_route_needs_one_that_is_not() {
    let config = parse_upstreams(&format!(
        "[[upstreams]]\nid = \"a\"\n{ACCOUNT}[[upstreams]]\nid = \"b\"\nstandby = true\n{ACCOUNT}"
    ))
    .unwrap();
    let route = anthropic(&config);
    assert!(!route.upstreams()[0].standby && route.upstreams()[1].standby);
    let weighted = parse_upstreams(&format!(
        "[[upstreams]]\nid = \"a\"\n{ACCOUNT}\
         [[upstreams]]\nid = \"b\"\nstandby = true\nweight = 2\n{ACCOUNT}"
    ))
    .unwrap_err();
    assert_eq!(
        weighted.to_string(),
        "upstreams \"b\": weight does not apply to a standby: standbys take failover in \
         config order"
    );
    // Every route is checked on its own: OpenAI's is all standby.
    let all_standby = parse_upstreams(&format!(
        "[[upstreams]]\n{ACCOUNT}[[upstreams]]\nstandby = true\n{OPENAI}"
    ))
    .unwrap_err();
    assert_eq!(
        all_standby.to_string(),
        "upstreams: the OpenAI API needs an upstream that is not standby: standbys take \
         only failover"
    );
}

#[test]
fn the_old_sections_are_gone() {
    for old in [
        format!("[upstream]\n{ACCOUNT}"),
        format!("[[routes.anthropic.upstreams]]\n{ACCOUNT}"),
    ] {
        let err = parse_upstreams(&old).unwrap_err().to_string();
        assert!(err.contains("unknown field"), "{err}");
    }
}

#[test]
fn models_are_names_or_prefixes() {
    let models = |entry: &str| {
        let config = parse_upstreams(&format!("[[upstreams]]\n{entry}")).unwrap();
        let route = anthropic(&config);
        let models = route.upstreams()[0].models.as_deref().map(<[_]>::to_vec);
        (models, route.reads_model())
    };
    let listed = crate::test_support::patterns(&["claude-*", "glm-5"]);
    assert_eq!(
        models(&format!("models = [\"claude-*\", \"glm-5\"]\n{ACCOUNT}")),
        (Some(listed), true)
    );
    // Without a list the body passes unread.
    assert_eq!(models(ACCOUNT), (None, false));
}

/// Passthrough on either route, loopback only: a request with the caller's
/// credential has one upstream.
#[test]
fn an_upstream_that_forwards_the_caller_credential_shares_no_model() {
    let forwarding = parse(FORWARDING).unwrap();
    assert_eq!(
        anthropic(&forwarding).upstreams()[0].provider_key,
        ProviderKey::ForwardCaller
    );
    let openai = "[[upstreams]]\nprovider = \"openai\"\nprovider_key = \"caller\"\n";
    let both = parse_upstreams(&format!("[[upstreams]]\n{FORWARDING}{openai}")).unwrap();
    for route in [anthropic(&both), both.routes.openai.as_ref().unwrap()] {
        assert_eq!(
            route.upstreams()[0].provider_key,
            ProviderKey::ForwardCaller
        );
    }
    // Anthropic's upstreams beside it do not make it share its route.
    let beside = parse_upstreams(&format!(
        "[[upstreams]]\nid = \"a\"\n{ACCOUNT}[[upstreams]]\nid = \"b\"\n{ACCOUNT}{openai}"
    ));
    assert!(beside.is_ok(), "{beside:?}");
    let two = parse_upstreams(&format!(
        "{}[[upstreams]]\nid = \"oa\"\n{OPENAI}",
        openai.replace("[[upstreams]]\n", "[[upstreams]]\nid = \"mine\"\n")
    ))
    .unwrap_err();
    let shares = "upstreams \"mine\": an entry that sends the caller's login or key can't share \
                  a model with the others for its API: give them models of their own, or give \
                  each a provider_key of its own";
    assert_eq!(two.to_string(), shares);
    // Another entry beside it, by what each of them lists.
    let beside = |mine: &str, other: &str| {
        let result = parse_upstreams(&format!(
            "[[upstreams]]\nid = \"mine\"\n{FORWARDING}{mine}\n\
             [[upstreams]]\nid = \"other\"\n{other}"
        ));
        result.map(|_| ()).map_err(|e| e.to_string())
    };
    let keyed = |lines: &str| format!("{ACCOUNT}{lines}");
    for (mine, other) in [
        ("", "models = [\"qwen3*\"]"),
        ("models = [\"claude-*\"]", ""),
        ("models = [\"claude-*\"]", "models = [\"qwen3*\"]"),
    ] {
        assert_eq!(beside(mine, &keyed(other)), Ok(()), "{mine} {other}");
    }
    for (mine, other) in [
        ("", ""),
        ("", "standby = true\nmodels = [\"claude-*\"]"),
        ("models = [\"claude-*\"]", "models = [\"claude-opus-5-6\"]"),
    ] {
        let refused = beside(mine, &keyed(other)).unwrap_err();
        assert_eq!(refused, shares, "{mine} {other}");
    }
    // A mistyped model would hand the caller's credential to the other's
    // provider.
    let twice = beside("", &format!("{FORWARDING}models = [\"glm-*\"]")).unwrap_err();
    assert_eq!(
        twice,
        "upstreams \"mine\": only one entry for an API can send the caller's login or key: \
         give the others a provider_key of their own"
    );
}

#[test]
fn openai_route_alone_or_beside_anthropic() {
    let openai = format!("[[upstreams]]\nid = \"oa\"\n{OPENAI}");
    let alone =
        Config::from_toml_str(&format!("[server]\nlisten = \"127.0.0.1:8080\"\n{openai}")).unwrap();
    assert!(alone.routes.anthropic.is_none());
    let route = alone.routes.openai.as_ref().unwrap();
    assert_eq!(route.upstreams()[0].provider, Provider::OpenAi);
    assert_eq!(
        alone.routes.get(Api::Responses).unwrap().upstreams().len(),
        1
    );
    assert!(alone.routes.get(Api::Messages).is_none());

    let both = Config::from_toml_str(&format!(
        "[server]\nlisten = \"127.0.0.1:8080\"\n[[upstreams]]\n{ACCOUNT}{openai}"
    ))
    .unwrap();
    assert_eq!(
        anthropic(&both).upstreams()[0].provider,
        Provider::Anthropic
    );
    let ids: Vec<_> = both.routes.upstreams().map(|u| &*u.id).collect();
    assert_eq!(ids, ["anthropic", "oa"]);
}

/// `base_url` is what the provider's page gives for its SDK: Anthropic's
/// adds the version to it, OpenAI's adds nothing.
#[test]
fn base_url_is_the_address_an_sdk_takes() {
    let at = |entry: &str, url: &str| {
        let config = parse(&format!("{entry}base_url = \"{url}\"\n")).unwrap();
        let upstream = config.routes.upstreams().next().unwrap();
        (upstream.api_url(), upstream.path_prefix.clone())
    };
    for (base_url, prefix) in [
        ("https://api.anthropic.com", "/v1"),
        ("https://api.anthropic.com/", "/v1"),
        ("https://openrouter.ai/api", "/api/v1"),
        ("https://api.deepseek.com/anthropic", "/anthropic/v1"),
        // One that has the version already is fine.
        ("https://gw.example.com/anthropic/v1/", "/anthropic/v1"),
        ("https://gw.example.com/v1beta", "/v1beta/v1"),
    ] {
        assert_eq!(at(ACCOUNT, base_url).1, prefix, "{base_url}");
    }
    for (base_url, prefix) in [
        ("https://api.openai.com/v1", "/v1"),
        ("https://api.openai.com/v1/", "/v1"),
        ("https://openrouter.ai/api/v1", "/api/v1"),
        ("https://api.z.ai/api/paas/v4", "/api/paas/v4"),
        (
            "https://generativelanguage.googleapis.com/v1beta/openai/",
            "/v1beta/openai",
        ),
        ("https://api.perplexity.ai", ""),
    ] {
        assert_eq!(at(OPENAI, base_url).1, prefix, "{base_url}");
    }
    assert_eq!(
        at(OPENAI, "https://openrouter.ai/api/v1/").0,
        "https://openrouter.ai/api/v1"
    );
}

/// A server on this machine, such as Ollama, may take requests without a
/// key; any other needs one, or the caller's.
#[test]
fn a_provider_on_this_machine_needs_no_key() {
    for host in ["localhost", "127.0.0.1", "[::1]"] {
        for provider in ["anthropic", "openai"] {
            let config = parse(&format!(
                "provider = \"{provider}\"\nbase_url = \"http://{host}:11434/v1\"\n"
            ))
            .unwrap();
            let upstream = config.routes.upstreams().next().unwrap();
            assert_eq!(upstream.provider_key, ProviderKey::None, "{host}");
            assert_eq!(upstream.provider_key.to_string(), "none");
        }
    }
    let keyed = parse(&format!("{OPENAI}base_url = \"http://localhost:11434/v1\"")).unwrap();
    assert_eq!(
        keyed.routes.upstreams().next().unwrap().provider_key,
        ProviderKey::Secret(Secret::Env("O".into()))
    );
    // Beside another, and with gateway tokens, unlike the caller's own.
    let shared = Config::from_toml_str(&format!(
        "[server]\nlisten = \"0.0.0.0:8080\"\n{TOKEN}[[upstreams]]\nid = \"openai\"\n{OPENAI}\
         [[upstreams]]\nid = \"ollama\"\nprovider = \"openai\"\nstandby = true\n\
         base_url = \"http://localhost:11434/v1\"\n"
    ));
    assert!(shared.is_ok(), "{shared:?}");
    let elsewhere = parse("provider = \"openai\"\nbase_url = \"https://llm.example/v1\"\n");
    assert!(
        elsewhere
            .unwrap_err()
            .to_string()
            .starts_with("upstreams \"openai\": set provider_key")
    );
}

#[test]
fn a_workspace_is_named_where_the_provider_takes_one() {
    let entry = |provider: &str, workspace: Option<&str>| {
        let workspace = workspace.map_or(String::new(), |id| format!("workspace_id = \"{id}\"\n"));
        format!(
            "[[upstreams]]\nprovider = \"{provider}\"\n{workspace}\
             base_url = \"https://aws-external-anthropic.us-west-2.api.aws\"\nprovider_key = {{ env = \"K\" }}\n"
        )
    };
    for (provider, workspace) in [
        ("claude-platform-aws", Some("wrkspc_01AbCdEf23GhIj")),
        ("anthropic", Some("wrkspc_01AbCdEf23GhIj")),
        ("anthropic", None),
        ("bedrock", Some("proj_5d5ykleja6cwpirysbb7")),
    ] {
        let config = parse_upstreams(&entry(provider, workspace)).unwrap();
        let upstream = &anthropic(&config).upstreams()[0];
        assert_eq!(upstream.workspace_id.as_deref(), workspace, "{provider}");
    }
    for (provider, workspace, expected) in [
        ("claude-platform-aws", None, "needs workspace_id"),
        ("claude-platform-aws", Some("ws-1"), "must be wrkspc_"),
        ("anthropic", Some("wrkspc_a-b"), "must be wrkspc_"),
        (
            "openai",
            Some("proj_1"),
            "an OpenAI key has its own project",
        ),
        ("vertex", Some("wrkspc_1"), "its base_url names the project"),
    ] {
        let err = parse_upstreams(&entry(provider, workspace))
            .map(|_| ())
            .unwrap_err()
            .to_string();
        assert!(err.contains(expected), "{provider}, {workspace:?}: {err}");
    }
}

#[test]
fn a_prefix_goes_in_front_of_the_names_that_need_it() {
    let bedrock = "provider = \"bedrock\"\nbase_url = \"https://b.example/anthropic\"";
    let own = |entry: &str, prefix: &str| format!("{entry}\nmodel_prefix = \"{prefix}\"");
    let us = own(bedrock, "us.anthropic.");
    let openrouter = own("provider = \"openai\"", "openai/");
    for (entry, model, sent) in [
        (bedrock, "claude-opus-5-5", "anthropic.claude-opus-5-5"),
        (
            us.as_str(),
            "claude-opus-5-6",
            "us.anthropic.claude-opus-5-6",
        ),
        // Bedrock's own names already.
        (
            bedrock,
            "anthropic.claude-opus-5-5",
            "anthropic.claude-opus-5-5",
        ),
        (
            us.as_str(),
            "global.anthropic.claude-opus-5-6",
            "global.anthropic.claude-opus-5-6",
        ),
        (openrouter.as_str(), "gpt-6.3-astra", "openai/gpt-6.3-astra"),
        (
            openrouter.as_str(),
            "openai/gpt-6.3-astra",
            "openai/gpt-6.3-astra",
        ),
        // `models` decides what comes here, not the prefix.
        (openrouter.as_str(), "qwen/qwen3", "openai/qwen/qwen3"),
        (
            "provider = \"anthropic\"",
            "claude-opus-5-6",
            "claude-opus-5-6",
        ),
    ] {
        let config = parse_upstreams(&format!(
            "[[upstreams]]\n{entry}\nprovider_key = {{ env = \"K\" }}\n"
        ))
        .unwrap();
        let upstream = config.routes.upstreams().next().unwrap();
        let prefix = upstream.model_prefix.as_ref();
        let prefix = prefix.and_then(|p| p.needed_by(model)).unwrap_or_default();
        assert_eq!(format!("{prefix}{model}"), sent, "{entry}");
    }
    for refused in ["", "a*", "a\\\"b", "a\\u0007"] {
        let error = parse_upstreams(&format!(
            "[[upstreams]]\n{}\nprovider_key = {{ env = \"K\" }}\n",
            own("provider = \"openai\"", refused)
        ))
        .map(|_| ())
        .unwrap_err()
        .to_string();
        assert!(error.contains("model_prefix must be"), "{refused}: {error}");
    }
}

/// A machine in Google Cloud has an account there, whose token goes to Google
/// alone.
#[test]
fn in_google_cloud_an_entry_needs_no_key() {
    let project = "/v1/projects/p/locations/global";
    let entry = |rest: &str, provider: &str, host: &str| {
        Config::from_toml_str(&format!(
            "{rest}[[upstreams]]\nprovider = \"{provider}\"\nbase_url = \"https://{host}\"\n"
        ))
    };
    for rest in ["", TOKEN] {
        for (provider, host) in [
            ("vertex", "aiplatform.googleapis.com"),
            ("vertex", "aiplatform.eu.rep.googleapis.com"),
            ("anthropic", "claude.googleapis.com"),
        ] {
            let config = entry(rest, provider, &format!("{host}{project}")).unwrap();
            let key = &anthropic(&config).upstreams()[0].provider_key;
            assert_eq!(key, &ProviderKey::Secret(Secret::GoogleAccount), "{host}");
            assert_eq!(key.to_string(), "Google's metadata server");
        }
        for (provider, host) in [
            ("vertex", "llm.example"),
            ("vertex", "googleapis.com.example"),
            // An API key of Google's goes there.
            ("openai", "generativelanguage.googleapis.com"),
        ] {
            let error = entry(rest, provider, &format!("{host}{project}")).unwrap_err();
            let start = format!("upstreams \"{provider}\": set provider_key to");
            assert!(error.to_string().starts_with(&start), "{host}: {error}");
        }
    }
    assert_eq!(
        Secret::GoogleAccount.every(),
        Some(Duration::from_secs(180))
    );
}

/// A machine at AWS can have a role, whose keys go only to the services there
/// that take them.
#[test]
fn at_aws_an_entry_needs_no_key() {
    let entry = |rest: &str, provider: &str, host: &str| {
        Config::from_toml_str(&format!(
            "{rest}[[upstreams]]\nprovider = \"{provider}\"\nbase_url = \"https://{host}/x\"\n\
             workspace_id = \"wrkspc_1\"\n"
        ))
    };
    for rest in ["", TOKEN] {
        for (provider, host, service, region) in [
            (
                "bedrock",
                "bedrock-runtime.us-west-2.amazonaws.com",
                "bedrock",
                "us-west-2",
            ),
            (
                "bedrock",
                "bedrock-runtime-fips.us-gov-west-1.amazonaws.com",
                "bedrock",
                "us-gov-west-1",
            ),
            (
                "bedrock",
                "bedrock-mantle.us-east-1.api.aws",
                "bedrock",
                "us-east-1",
            ),
            (
                "claude-platform-aws",
                "aws-external-anthropic.eu-central-1.api.aws",
                "aws-external-anthropic",
                "eu-central-1",
            ),
        ] {
            let config = entry(rest, provider, host).unwrap();
            let key = &anthropic(&config).upstreams()[0].provider_key;
            let role = Secret::AwsRole {
                service,
                region: region.to_owned(),
            };
            assert_eq!(role.every(), Some(Duration::from_secs(180)));
            assert_eq!(key, &ProviderKey::Secret(role), "{host}");
            assert_eq!(key.to_string(), "this machine's role at AWS");
        }
        for host in [
            // Those of a VPC and of another service, and a name that only
            // looks like one of AWS's.
            "vpce-1-2.bedrock-runtime.us-west-2.vpce.amazonaws.com",
            "s3.us-west-2.amazonaws.com",
            "bedrock-runtime.us-west-2.amazonaws.com.example",
            "bedrock-runtime.amazonaws.com",
        ] {
            let error = entry(rest, "bedrock", host).unwrap_err();
            let start = "upstreams \"bedrock\": set provider_key to";
            assert!(error.to_string().starts_with(start), "{host}: {error}");
        }
    }
}

/// Each has its own rules for the address, and for where a key goes.
#[test]
fn an_address_in_a_cloud_names_its_region_or_project() {
    let entry = |provider: &str, url: &str| {
        parse_upstreams(&format!(
            "[[upstreams]]\nprovider = \"{provider}\"\nbase_url = \"{url}\"\n\
             provider_key = {{ env = \"K\" }}\n"
        ))
    };
    let bedrock = "https://bedrock-mantle.us-east-1.api.aws/anthropic";
    let project = "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global";
    let workspace = "https://claude.googleapis.com/v1/projects/p/locations/global/\
                     workspaces/wrkspc_1/invoke";
    for (provider, url, prefix, only_bearer) in [
        ("bedrock", bedrock, "/anthropic/v1", false),
        (
            "vertex",
            project,
            "/v1/projects/my-project/locations/global",
            true,
        ),
        // Whose server it is doesn't matter there.
        (
            "vertex",
            "http://127.0.0.1:9/projects/p/locations/eu/",
            "/projects/p/locations/eu",
            true,
        ),
        // Anthropic runs this one in Google's cloud.
        (
            "anthropic",
            workspace,
            "/v1/projects/p/locations/global/workspaces/wrkspc_1/invoke/v1",
            true,
        ),
        ("anthropic", "https://googleapis.com.example", "/v1", false),
        (
            "anthropic",
            "https://my-company.services.ai.azure.com/anthropic",
            "/anthropic/v1",
            false,
        ),
    ] {
        let config = entry(provider, url).unwrap();
        let upstream = &anthropic(&config).upstreams()[0];
        assert_eq!(upstream.path_prefix, prefix, "{url}");
        assert_eq!(upstream.takes_only_bearer(), only_bearer, "{url}");
    }
    for wrong in [
        "https://aiplatform.googleapis.com",
        "https://aiplatform.googleapis.com/v1/projects/my-project",
        "https://aiplatform.googleapis.com/v1/projects/my-project/locations/",
        "https://aiplatform.googleapis.com/v1/projects//locations/global",
        "https://aiplatform.googleapis.com/v1/projects/p/locations/global/publishers/anthropic",
    ] {
        let error = entry("vertex", wrong).unwrap_err().to_string();
        assert_eq!(
            error,
            format!(
                "upstreams \"vertex\": set base_url: a Vertex AI URL ends in its project and \
                 location, such as {project}"
            ),
            "{wrong}"
        );
    }
}

#[test]
fn pricing_scoped_to_upstreams_names_upstreams() {
    let upstreams = format!(
        "[[upstreams]]\nid = \"aws-east\"\n{ACCOUNT}\
         [pricing]\nversion = \"v\"\n[[pricing.prices]]\nmodels = [\"claude-*\"]\n\
         input = \"1\"\noutput = \"2\"\nupstreams = [\"UPSTREAM\"]\n"
    );
    let ok = parse_upstreams(&upstreams.replace("UPSTREAM", "aws-east")).unwrap();
    assert_eq!(&*ok.pricing.unwrap().entries[0].upstreams[0], "aws-east");
    let err = parse_upstreams(&upstreams.replace("UPSTREAM", "aws-wset"))
        .map(|_| ())
        .unwrap_err();
    assert!(
        err.to_string().contains("must name one of [[upstreams]]"),
        "{err}"
    );
}
