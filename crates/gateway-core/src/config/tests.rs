use super::*;
use crate::test_support::config;

fn anthropic(config: &Config) -> &Route {
    config.routes.anthropic.as_ref().unwrap()
}

/// An upstream that needs no key of its own.
const FORWARDING: &str = "provider = \"anthropic\"\nprovider_key = \"caller\"\n";
/// The entry of alice's token, `wye_a`.
const TOKEN: &str = "[[auth.tokens]]\nname = \"alice\"\n\
     sha256 = \"af51bdb2629cd43623d80da34ac57d5c64d37821a7d3158b3d29404e23a54e03\"\n";

fn parse(upstream: &str) -> Result<Config, ConfigError> {
    Config::from_toml_str(&format!("[[upstreams]]\n{upstream}"))
}

/// `error` in the only upstream, named by its provider.
fn in_upstream(error: ConfigError) -> ConfigError {
    ConfigError::Upstream {
        id: "anthropic".into(),
        error: Box::new(error),
    }
}

/// A forwarding gateway with extra `[server]` lines.
fn server(lines: &str) -> Result<Config, ConfigError> {
    Config::from_toml_str(&format!(
        "[server]\nlisten = \"{DEFAULT_LISTEN}\"\n{lines}\n[[upstreams]]\n{FORWARDING}"
    ))
}

#[test]
fn minimal_config_gets_defaults() {
    let config =
        parse("provider = \"anthropic\"\nprovider_key = { env = \"ANTHROPIC_API_KEY\" }").unwrap();
    assert_eq!(
        config.server.max_request_body_bytes,
        DEFAULT_MAX_REQUEST_BODY_BYTES
    );
    let upstream = &anthropic(&config).upstreams()[0];
    assert_eq!(upstream.scheme, Scheme::HTTPS);
    assert_eq!(upstream.authority.as_str(), "api.anthropic.com");
    assert_eq!(upstream.path_prefix, "/v1");
    assert_eq!(
        upstream.provider_key,
        ProviderKey::Secret(Secret::Env("ANTHROPIC_API_KEY".into()))
    );
    assert_eq!(upstream.response_header_timeout, Duration::from_secs(600));
}

/// What a program on this machine gets without any setup: its own login or
/// key goes to the provider it is for, and nobody else can reach the gateway.
#[test]
fn an_empty_config_passes_the_callers_login_on_to_anthropic_and_openai() {
    for empty in ["", "upstreams = []", "[server]\nshutdown_grace = \"5s\""] {
        let config = Config::from_toml_str(empty).unwrap();
        assert!(config.server.listen.ip().is_loopback());
        let served: Vec<_> = config
            .routes
            .upstreams()
            .map(|u| (&*u.id, u.api_url(), u.provider_key.clone()))
            .collect();
        assert_eq!(
            served,
            [
                (
                    "anthropic",
                    "https://api.anthropic.com/v1".into(),
                    ProviderKey::ForwardCaller
                ),
                (
                    "openai",
                    "https://api.openai.com/v1".into(),
                    ProviderKey::ForwardCaller
                ),
            ]
        );
    }
    // With an entry, only what is listed.
    let openai = Config::from_toml_str("[[upstreams]]\nprovider = \"openai\"").unwrap();
    assert!(openai.routes.anthropic.is_none() && openai.routes.openai.is_some());
}

#[test]
fn server_is_optional_and_listens_on_loopback_port_9930() {
    let bare = Config::from_toml_str(&format!("[[upstreams]]\n{FORWARDING}")).unwrap();
    assert_eq!(bare.server.listen.to_string(), "127.0.0.1:9930");
    let written = server("").unwrap();
    assert_eq!(
        format!("{:?}", bare.server),
        format!("{:?}", written.server)
    );
    let empty = Config::from_toml_str(&format!("[server]\n[[upstreams]]\n{FORWARDING}"));
    assert_eq!(empty.unwrap().server.listen, bare.server.listen);
}

#[test]
fn rejects_non_loopback_listen() {
    let err = Config::from_toml_str(&format!(
        "[server]\nlisten = \"0.0.0.0:8080\"\n[[upstreams]]\n{FORWARDING}"
    ))
    .unwrap_err();
    assert!(matches!(err, ConfigError::NonLoopbackListen(_)));
}

#[test]
fn an_address_that_is_not_one_is_refused_with_an_example() {
    for listen in ["localhost:8080", "8080", ":8080", "127.0.0.1", ""] {
        let config = format!("[server]\nlisten = \"{listen}\"\n[[upstreams]]\n{FORWARDING}");
        assert_eq!(
            Config::from_toml_str(&config).unwrap_err().to_string(),
            format!(
                "server.listen: \"{listen}\" is not an IP address and a port, such as 127.0.0.1:9930"
            )
        );
    }
}

#[test]
fn https_needs_a_certificate_and_its_key() {
    assert_eq!(server("").unwrap().server.certificate, None);
    let both = "cert_file = \"tls/chain.pem\"\nkey_file = \"/run/secrets/key.pem\"";
    assert_eq!(
        server(both).unwrap().server.certificate,
        Some(Certificate {
            cert_file: "tls/chain.pem".into(),
            key_file: "/run/secrets/key.pem".into(),
        })
    );
    let together = "server: cert_file and key_file go together";
    for (lines, why) in [
        ("cert_file = \"chain.pem\"", together),
        ("key_file = \"key.pem\"", together),
        (
            "cert_file = \"\"\nkey_file = \"key.pem\"",
            "server.cert_file must not be empty",
        ),
        (
            "cert_file = \"chain.pem\"\nkey_file = \"\"",
            "server.key_file must not be empty",
        ),
        // Doesn't repeat the key.
        (
            "cert_file = \"chain.pem\"\nkey_file = \"\"\"-----BEGIN PRIVATE KEY-----\nSECRET\"\"\"",
            "server: cert_file and key_file are the paths of two files, not what is in them",
        ),
    ] {
        assert_eq!(server(lines).unwrap_err().to_string(), why, "{lines}");
    }
}

#[test]
fn rejects_unknown_fields() {
    let err = parse(&format!("{FORWARDING}api_key = \"sk-secret\"")).unwrap_err();
    assert!(matches!(err, ConfigError::Parse(_)));
}

/// A key pasted where the config names its source, or a password in a URL,
/// would go from the message into a log that others read.
#[test]
fn an_error_does_not_repeat_what_may_be_a_secret() {
    let upstream = |line: &str| format!("[[upstreams]]\nprovider = \"anthropic\"\n{line}");
    let section = |lines: &str| format!("[[upstreams]]\n{FORWARDING}{lines}");
    for (config, says) in [
        (
            upstream("provider_key = \"sk-SECRET\""),
            "invalid configuration: line 3: invalid type: string, expected \
             { env = \"NAME\" }, { file = \"path\" }, { command = \"...\" } or \"caller\" \
             in `upstreams.provider_key`",
        ),
        (
            upstream("provider_key = { env = \"sk-SECRET\" }"),
            "upstreams \"anthropic\": provider_key: env must be the name of an environment \
             variable (letters, digits and _), not its value",
        ),
        (
            upstream("provider_key = { value = \"sk-SECRET\" }"),
            "line 3: unknown field `value`",
        ),
        (upstream("provider_key = sk-SECRET"), "line 3: "),
        (
            upstream("api_key = \"sk-SECRET\""),
            "line 3: unknown field `api_key`",
        ),
        (
            upstream("headers = { x-team = [\"SECRET\"] }"),
            "line 3: a header's value is \"text\", { env = \"NAME\" }, { file = \"path\" } or \
             { command = \"...\" } in `upstreams.headers.x-team`",
        ),
        (
            upstream("headers = { x-team = { value = \"SECRET\" } }"),
            "line 3: a header's value is \"text\", ",
        ),
        (
            upstream("headers = \"x-team: SECRET\""),
            "line 3: invalid type: string, expected a map",
        ),
        (
            upstream("headers = { x-team = \"SECRET\\n\" }"),
            "upstreams \"anthropic\": headers \"x-team\": the value has a line break or \
             another control character",
        ),
        (
            upstream("standby = \"sk-\\\"SECRET\\\", expected \""),
            "line 3: invalid type: string, expected a boolean",
        ),
        (
            upstream("base_url = \"https://me:SECRET@proxy.example\""),
            "base_url: credentials in the URL are not allowed",
        ),
        (
            upstream("base_url = \"https://proxy.example/?key=SECRET\""),
            "base_url: query strings are not allowed",
        ),
        (
            section("[telemetry]\notlp_endpoint = \"https://me:SECRET@otel.example\""),
            "telemetry.otlp_endpoint: credentials",
        ),
        (
            section("[telemetry]\notlp_endpoint = \"http://[::1]\"\notlp_headers = \"SECRET\""),
            "line 6: invalid type: string",
        ),
        (
            upstream(
                "provider_key = { env = \"K\" }\n[[auth.tokens]]\nname = \"a\"\n\
                 sha256 = \"wye_SECRET\"",
            ),
            "auth: token \"a\": sha256 must be",
        ),
        (
            section("[auth]\ntokens = \"wye_SECRET\""),
            "line 5: invalid type: string",
        ),
    ] {
        let error = Config::from_toml_str(&config).unwrap_err().to_string();
        assert!(error.contains(says), "{config}\n{error}");
        assert!(!error.contains("SECRET"), "{config}\n{error}");
    }
}

/// The caller's login goes to the provider it is for without being told to,
/// and to any other address only when the config says so.
#[test]
fn a_provider_key_is_the_callers_or_a_secret() {
    let error = |lines: &str| {
        parse(&format!("provider = \"anthropic\"\n{lines}"))
            .unwrap_err()
            .to_string()
    };
    let own = parse("provider = \"anthropic\"").unwrap();
    assert_eq!(
        anthropic(&own).upstreams()[0].provider_key,
        ProviderKey::ForwardCaller
    );
    // Written out, the provider's own address is the same address.
    let written = parse("provider = \"anthropic\"\nbase_url = \"https://API.anthropic.com/v1\"");
    assert_eq!(
        anthropic(&written.unwrap()).upstreams()[0].provider_key,
        ProviderKey::ForwardCaller
    );
    let elsewhere = "base_url = \"https://openrouter.ai/api\"\n";
    assert_eq!(
        error(elsewhere),
        "upstreams \"anthropic\": set provider_key to { env = \"NAME\" } or \
         { file = \"path\" }, or to \"caller\" to send each caller's login or key to this \
         base_url"
    );
    let told = parse(&format!("{FORWARDING}{elsewhere}")).unwrap();
    assert_eq!(
        anthropic(&told).upstreams()[0].provider_key,
        ProviderKey::ForwardCaller
    );
    assert_eq!(
        parse("provider = \"anthropic\"\nprovider_key = { env = \"1BAD\" }").unwrap_err(),
        in_upstream(ConfigError::InvalidEnvName("provider_key"))
    );
    // One shape for every secret.
    for other in [
        "provider_key_env = \"K\"",
        "provider_key_file = \"k\"",
        "provider_key = \"K\"",
    ] {
        assert!(error(other).contains("invalid configuration"), "{other}");
    }
}

/// Someone who updates Wye 0.2 learns from the error what to write instead.
#[test]
fn a_setting_of_an_older_version_says_what_replaces_it() {
    for (old, new) in [
        (
            "[[upstreams]]\nforward_caller_credential = true",
            "line 2: `forward_caller_credential = true` is now `provider_key = \"caller\"`",
        ),
        (
            "[auth]\naudience = \"wye\"",
            "line 2: tokens are no longer signed",
        ),
        (
            "[auth]\nsigning_keys = []",
            "line 2: tokens are no longer signed",
        ),
        (
            "[auth]\nmax_gateway_token_ttl = \"7d\"",
            "line 2: tokens are no longer signed",
        ),
        (
            "[[pricing.prices]]\ncache_write_5m = 1.0",
            "line 2: `cache_write_5m` is now `cache_write`",
        ),
        (
            "[[pricing.prices]]\ncache_write_1h = 1.0",
            "line 2: `cache_write_1h` is now `cache_write_long`",
        ),
        (
            "[cache_diagnostics]\nsample_percent = 100",
            "line 1: `[cache_diagnostics]` is gone",
        ),
    ] {
        let error = Config::from_toml_str(old).unwrap_err().to_string();
        assert!(
            error.starts_with(&format!("invalid configuration: {new}")),
            "{error}"
        );
    }
}

#[test]
fn base_url_rules() {
    for (url, ok) in [
        ("http://127.0.0.1:9000", true),
        ("http://localhost:9000", true),
        ("http://[::1]:9000", true),
        ("http://api.anthropic.com", false),
        ("ftp://api.anthropic.com", false),
        ("https://api.anthropic.com/?x=1", false),
        ("https://user:pw@api.anthropic.com", false),
        ("/relative", false),
    ] {
        let result = parse(&format!("{FORWARDING}base_url = \"{url}\""));
        assert_eq!(result.is_ok(), ok, "{url}: {result:?}");
    }
}

#[test]
fn ca_file_is_kept_as_written() {
    let config = parse(&format!("{FORWARDING}ca_file = \"certs/ca.pem\"")).unwrap();
    assert_eq!(
        anthropic(&config).upstreams()[0].ca_file,
        Some(PathBuf::from("certs/ca.pem"))
    );
    assert_eq!(
        anthropic(&parse(FORWARDING).unwrap()).upstreams()[0].ca_file,
        None
    );
    assert_eq!(
        parse(&format!("{FORWARDING}ca_file = \"\"")).unwrap_err(),
        in_upstream(ConfigError::Empty("ca_file"))
    );
}

#[test]
fn lifecycle_defaults_and_zero_limits_rejected() {
    let config = parse(FORWARDING).unwrap();
    assert_eq!(config.server.max_concurrent_requests, 10_000);
    assert_eq!(config.server.drain_delay, Duration::ZERO);
    assert_eq!(config.server.shutdown_grace, Duration::from_secs(30));
    assert_eq!(
        server("max_concurrent_requests = 0").unwrap_err(),
        ConfigError::Zero("server.max_concurrent_requests")
    );
    let timers = server("drain_delay = \"10s\"\nshutdown_grace = \"2m\"").unwrap();
    assert_eq!(timers.server.drain_delay, Duration::from_secs(10));
    assert_eq!(timers.server.shutdown_grace, Duration::from_secs(120));
    assert_eq!(
        server("drain_delay = \"10\"").unwrap_err().to_string(),
        "server.drain_delay must be a duration such as 30s, 10m, 8h, 7d"
    );
    assert!(
        server("drain_delay = 10")
            .unwrap_err()
            .to_string()
            .starts_with("invalid configuration")
    );
}

/// Internal bounds are fixed or follow from the configured ones, never
/// configured themselves.
#[test]
fn internal_bounds_are_derived_not_configured() {
    let config = parse(FORWARDING).unwrap();
    assert_eq!(config.server.max_total_held_bytes(), 64 * 1024 * 1024);
    assert_eq!(config.server.max_connections(), 20_000);
    let small = server("max_request_body_bytes = 1024\nmax_concurrent_requests = 100").unwrap();
    // One body may be held whole, and a request in flight holds a connection.
    assert_eq!(small.server.max_total_held_bytes(), 2048);
    assert_eq!(small.server.max_connections(), 200);
    assert_eq!(
        server("max_concurrent_requests = 1000000")
            .unwrap()
            .server
            .max_connections(),
        MAX_CONNECTIONS
    );
    for gone in [
        "max_total_held_bytes = 1048576",
        "max_total_kept_bytes = 1024",
        "max_connections = 100",
        "client_write_timeout = \"1m\"",
        "client_write_timeout_secs = 60",
        "drain_delay_secs = 0",
    ] {
        assert!(
            server(gone)
                .unwrap_err()
                .to_string()
                .contains("unknown field"),
            "{gone}"
        );
    }
}

#[test]
fn rejects_zero_timeouts_and_timers_past_a_day() {
    let upstream = |lines: &str| parse(&format!("{FORWARDING}{lines}"));
    let config = upstream(
        "connect_timeout = \"3s\"\nresponse_header_timeout = \"10m\"\nstream_idle_timeout = \"1h\"",
    )
    .unwrap();
    let timers = &anthropic(&config).upstreams()[0];
    assert_eq!(timers.connect_timeout, Duration::from_secs(3));
    assert_eq!(timers.response_header_timeout, Duration::from_secs(600));
    assert_eq!(timers.stream_idle_timeout, Duration::from_secs(3600));
    assert_eq!(
        upstream("stream_idle_timeout = \"0s\"").unwrap_err(),
        in_upstream(ConfigError::Zero("stream_idle_timeout"))
    );
    assert_eq!(
        upstream("stream_idle_timeout = \"86401s\"").unwrap_err(),
        in_upstream(ConfigError::TooLong {
            field: "stream_idle_timeout",
            max: Duration::from_secs(86_400)
        })
    );
    // The largest number would overflow `Instant + timeout`.
    assert!(matches!(
        server(&format!("shutdown_grace = \"{}s\"", u64::MAX)),
        Err(ConfigError::TooLong { .. })
    ));
    assert_eq!(
        server("shutdown_grace = \"2d\"").unwrap_err().to_string(),
        "server.shutdown_grace must be at most 1d"
    );
    assert!(server("shutdown_grace = \"1d\"").is_ok());
    assert!(server("shutdown_grace = \"0s\"").is_ok());
    assert_eq!(
        upstream("connect_timeout = \"ten\"").unwrap_err(),
        in_upstream(ConfigError::Duration("connect_timeout"))
    );
    assert!(
        upstream("connect_timeout_secs = 10")
            .unwrap_err()
            .to_string()
            .contains("unknown field")
    );
}

#[test]
fn telemetry_endpoint_gets_the_logs_path() {
    let with = |t: &str| config(&format!("[telemetry]\n{t}"));
    let otlp = |t: &str| with(t).unwrap().telemetry.otlp.unwrap();
    let local = otlp("otlp_endpoint = \"http://localhost:4318\"");
    assert_eq!(local.logs_uri, "http://localhost:4318/v1/logs");
    assert_eq!(local.metrics_uri, "http://localhost:4318/v1/metrics");
    assert_eq!(local.traces_uri, "http://localhost:4318/v1/traces");
    assert_eq!(local.service_name, "wye");
    assert_eq!(local.headers, None);
    let hosted = otlp(
        "otlp_endpoint = \"https://otlp.example.com/otel/\"\notlp_headers = { env = \"OTLP_HEADERS\" }\nservice_name = \"gw\"",
    );
    assert_eq!(hosted.logs_uri, "https://otlp.example.com/otel/v1/logs");
    assert_eq!(hosted.headers, Some(Secret::Env("OTLP_HEADERS".into())));
    assert_eq!(
        otlp(
            "otlp_endpoint = \"http://localhost:4318\"\notlp_headers = { file = \"otlp.headers\" }"
        )
        .headers,
        Some(Secret::File("otlp.headers".into()))
    );
    for bad in [
        "otlp_endpoint = \"ftp://c\"",
        "otlp_endpoint = \"http://c/?x=1\"",
        "otlp_endpoint = \"/relative\"",
        // Secrets come from otlp_headers, never from the URL.
        "otlp_endpoint = \"https://user:secret@collector\"",
        // Records and OTLP headers would cross the network in the clear.
        "otlp_endpoint = \"http://collector:4318\"",
        "otlp_endpoint = \"http://10.0.0.5:4318\"",
        "otlp_endpoint = \"https://collector:\"",
        "otlp_endpoint = \"https://collector:0\"",
        "otlp_endpoint = \"https://collector:65536\"",
        "otlp_endpoint = \"https://[2001:db8::1]:99999\"",
    ] {
        assert!(
            matches!(with(bad), Err(ConfigError::InvalidUrl { .. })),
            "{bad}"
        );
    }
    assert!(config("").unwrap().telemetry.otlp.is_none());
    for good in [
        "http://127.0.0.1:4318",
        "http://[::1]:4318",
        "https://[2001:db8::1]",
        "https://collector:65535",
    ] {
        let endpoint = format!("otlp_endpoint = \"{good}\"");
        assert!(with(&endpoint).is_ok(), "{good}");
    }
    assert_eq!(
        with("otlp_endpoint = \"http://collector:4318\"")
            .unwrap_err()
            .to_string(),
        "telemetry.otlp_endpoint: plain http is allowed only for loopback hosts"
    );
}

#[test]
fn prometheus_gets_an_address_of_its_own() {
    let with = |t: &str| config(&format!("[telemetry]\n{t}")).map(|config| config.telemetry);
    // Without a collector, and on every interface without tokens.
    for listen in ["127.0.0.1:9931", "0.0.0.0:9931", "[::1]:0"] {
        let telemetry = with(&format!("prometheus_listen = \"{listen}\"")).unwrap();
        assert_eq!(telemetry.prometheus_listen.unwrap().to_string(), listen);
        assert!(telemetry.otlp.is_none());
    }
    let both = "otlp_endpoint = \"http://[::1]\"\nprometheus_listen = \"127.0.0.1:9931\"";
    let both = with(both).unwrap();
    assert!(both.otlp.is_some() && both.prometheus_listen.is_some());

    for (lines, why) in [
        (
            "",
            "telemetry: set otlp_endpoint or prometheus_listen, or leave out [telemetry]",
        ),
        (
            "prometheus_listen = \"9931\"",
            "telemetry.prometheus_listen: \"9931\" is not an IP address and a port, such as \
             127.0.0.1:9930",
        ),
        (
            "prometheus_listen = \"127.0.0.1:9930\"",
            "telemetry.prometheus_listen must be another address than server.listen",
        ),
        (
            "prometheus_listen = \"127.0.0.1:9931\"\nservice_name = \"gw\"",
            "telemetry: otlp_headers and service_name go with an otlp_endpoint",
        ),
        (
            "prometheus_listen = \"127.0.0.1:9931\"\notlp_headers = { env = \"HEADERS\" }",
            "telemetry: otlp_headers and service_name go with an otlp_endpoint",
        ),
    ] {
        assert_eq!(with(lines).unwrap_err().to_string(), why, "{lines}");
    }
    let free = "[server]\nlisten = \"127.0.0.1:0\"\n\
                [telemetry]\nprometheus_listen = \"127.0.0.1:0\"\n";
    assert!(Config::from_toml_str(free).is_ok(), "two free ports");
}

#[test]
fn a_provider_key_comes_from_the_environment_a_file_or_a_command() {
    let config =
        parse("provider = \"anthropic\"\nprovider_key = { file = \"secrets/key\" }").unwrap();
    assert_eq!(
        anthropic(&config).upstreams()[0].provider_key,
        ProviderKey::Secret(Secret::File(PathBuf::from("secrets/key")))
    );
    assert_eq!(
        anthropic(&config).upstreams()[0].provider_key.to_string(),
        "secrets/key"
    );
    let error = |key: &str| {
        parse(&format!("provider = \"anthropic\"\n{key}"))
            .unwrap_err()
            .to_string()
    };
    for none_or_several in [
        "{}",
        "{ file = \"k\", env = \"K\" }",
        "{ file = \"k\", command = \"cat k\" }",
        "{ env = \"K\", command = \"cat k\", every = \"1h\" }",
    ] {
        assert_eq!(
            error(&format!("provider_key = {none_or_several}")),
            "upstreams \"anthropic\": provider_key must name one source: \
             { env = \"NAME\" }, { file = \"path\" } or { command = \"...\" }"
        );
    }
    assert!(
        error("provider_key = { env = \"K\", vault = \"x\" }").contains("unknown field `vault`")
    );
    for empty in ["{ file = \"\" }", "{ command = \" \" }"] {
        assert_eq!(
            parse(&format!("provider = \"anthropic\"\nprovider_key = {empty}")).unwrap_err(),
            in_upstream(ConfigError::Empty("provider_key"))
        );
    }
    assert_eq!(
        error("provider_key = { file = \"k\", every = \"1h\" }"),
        "upstreams \"anthropic\": every goes with a command; a file is read again whenever it \
         changes"
    );
}

#[test]
fn a_command_runs_again_only_with_every() {
    let key = |every: &str| {
        parse(&format!(
            "provider = \"anthropic\"\nprovider_key = {{ command = \"op read x\"{every} }}"
        ))
    };
    for (written, every) in [
        ("", None),
        (", every = \"45m\"", Some(Duration::from_secs(2700))),
    ] {
        let config = key(written).unwrap();
        let ProviderKey::Secret(secret) = &anthropic(&config).upstreams()[0].provider_key else {
            panic!("{written}");
        };
        let line = "op read x".to_owned();
        assert_eq!(secret, &Secret::Command { line, every });
        assert_eq!(secret.every(), every);
        // A key may be part of the line.
        assert_eq!(secret.to_string(), "a command");
    }
    // Google's access tokens end after an hour, its API keys don't.
    let minutes = |n: u64| Some(Duration::from_secs(n * 60));
    let project = "aiplatform.googleapis.com/v1/projects/p/locations/global";
    for (provider, address, written, every) in [
        ("vertex", project, "", minutes(3)),
        ("vertex", project, ", every = \"30m\"", minutes(30)),
        (
            "anthropic",
            "claude.googleapis.com/v1/projects/p",
            "",
            minutes(3),
        ),
        ("anthropic", "llm.example", "", None),
        (
            "openai",
            "generativelanguage.googleapis.com/v1beta/openai",
            "",
            None,
        ),
    ] {
        let config = parse(&format!(
            "provider = \"{provider}\"\nbase_url = \"https://{address}\"\n\
             provider_key = {{ command = \"gcloud\"{written} }}"
        ))
        .unwrap();
        let ProviderKey::Secret(secret) = &config.routes.upstreams().next().unwrap().provider_key
        else {
            panic!("{address}");
        };
        assert_eq!(secret.every(), every, "{address}{written}");
    }
    for (written, why) in [
        (", every = \"0s\"", "every must be greater than zero"),
        (
            ", every = \"45\"",
            "every must be a duration such as 30s, 10m, 8h, 7d",
        ),
    ] {
        assert_eq!(
            key(written).unwrap_err().to_string(),
            format!("upstreams \"anthropic\": {why}")
        );
    }
}

#[test]
fn a_header_is_text_or_a_secret() {
    let config = parse(&format!(
        "{FORWARDING}headers = {{ X-Team = \"search\", x-token = {{ file = \"token\" }}, \
         x-next = {{ command = \"next\", every = \"1h\" }} }}"
    ))
    .unwrap();
    let headers = &anthropic(&config).upstreams()[0].headers;
    let next = Secret::Command {
        line: "next".to_owned(),
        every: Some(Duration::from_secs(3600)),
    };
    assert_eq!(headers.len(), 3);
    for (name, text) in [
        ("x-team", HeaderText::Plain("search".parse().unwrap())),
        ("x-token", HeaderText::Secret(Secret::File("token".into()))),
        ("x-next", HeaderText::Secret(next)),
    ] {
        assert_eq!(headers[name], text);
    }
    // Someone may have put a token there.
    assert!(!format!("{headers:?}").contains("search"));
}

#[test]
fn a_header_that_no_config_can_set_is_refused() {
    let headers = |written: &str| parse(&format!("{FORWARDING}headers = {{ {written} }}"));
    let single = "it belongs to a single request or connection, so the config can't set it";
    for (name, value, why) in [
        ("Host", "\"llm.example\"", single),
        ("te", "\"trailers\"", single),
        ("proxy-authorization", "{ env = \"LOGIN\" }", single),
        ("anthropic-beta", "\"context-1m-2025-08-07\"", single),
        ("OpenAI-Beta", "\"responses=experimental\"", single),
        ("accept-encoding", "\"gzip\"", single),
        ("x team", "\"search\"", "HTTP doesn't allow this name"),
        ("", "\"search\"", "HTTP doesn't allow this name"),
        (
            "x-team",
            "\"a\", X-Team = \"b\"",
            "it's there twice, since upper and lower case are the same in a header's name",
        ),
        (
            "x-team",
            "{ env = \"$TEAM\" }",
            "value: env must be the name of an environment variable (letters, digits and _), \
             not its value",
        ),
        (
            "x-team",
            "{}",
            "value must name one source: { env = \"NAME\" }, { file = \"path\" } or \
             { command = \"...\" }",
        ),
    ] {
        let error = headers(&format!("\"{name}\" = {value}")).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("upstreams \"anthropic\": headers {name:?}: {why}")
        );
    }
    let many = |count: usize| {
        let written: Vec<_> = (0..count).map(|n| format!("x-{n} = \"\"")).collect();
        headers(&written.join(", "))
    };
    assert_eq!(
        anthropic(&many(16).unwrap()).upstreams()[0].headers.len(),
        16
    );
    assert_eq!(
        many(17).unwrap_err(),
        in_upstream(ConfigError::Invalid(
            "headers: an upstream takes at most 16"
        ))
    );
}

#[test]
fn http_version_is_auto_unless_pinned_to_1_1() {
    assert_eq!(
        anthropic(&parse(FORWARDING).unwrap()).upstreams()[0].http_version,
        UpstreamHttpVersion::Auto
    );
    assert_eq!(
        anthropic(&parse(&format!("{FORWARDING}http_version = \"1.1\"")).unwrap()).upstreams()[0]
            .http_version,
        UpstreamHttpVersion::Http1
    );
    assert_eq!(
        parse(&format!("{FORWARDING}http_version = \"2\"")).unwrap_err(),
        in_upstream(ConfigError::Invalid(
            "http_version must be \"auto\" or \"1.1\""
        ))
    );
}

mod auth;
mod examples;
mod models;
mod routes;
