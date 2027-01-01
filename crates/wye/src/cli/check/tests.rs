use bytes::Bytes;
use gateway_core::date::midnight;
use http::Method;

use super::*;

/// The report on what `config` needs, and whether all of it is there. Another
/// thread makes it, while this one runs the stand-ins for the services.
async fn services(config: &Config, dir: &Path) -> (String, bool) {
    let (config, dir) = (config.clone(), dir.to_owned());
    let checks = tokio::task::spawn_blocking(move || super::services(&config, &dir, None));
    report(&checks.await.unwrap().unwrap())
}

#[tokio::test]
async fn reports_each_problem_and_what_works() {
    let upstream = wye_testkit::spawn_upstream(
        |_req: http::Request<hyper::body::Incoming>| async {
            http::Response::new(http_body_util::Full::new(Bytes::new()))
        },
        None,
        None,
    )
    .await;
    // Setting variables is unsafe in edition 2024: PATH stands in for a set
    // key, a surely unset name for a missing one.
    let config = Config::from_toml_str(&format!(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nid = \"up\"\nbase_url = \"http://{upstream}\"\nprovider_key = {{ env = \"PATH\" }}\n\
         [[upstreams]]\nprovider = \"anthropic\"\nid = \"down\"\nbase_url = \"http://127.0.0.1:1\"\n\
         provider_key = {{ env = \"WYE_CHECK_SURELY_UNSET\" }}\n"
    ))
    .unwrap();
    let (report, ok) = services(&config, Path::new(".")).await;
    assert!(!ok, "{report}");
    assert!(
        report.contains("ok    upstream up: provider key $PATH set (sent as x-api-key)"),
        "{report}"
    );
    assert!(
        report.contains(&format!(
            "ok    upstream up: http://{upstream}/v1/messages reachable"
        )),
        "{report}"
    );
    assert!(
        report.contains(
            "FAIL  upstream down: environment variable WYE_CHECK_SURELY_UNSET is not set"
        ),
        "{report}"
    );
    assert!(
        report.contains("FAIL  upstream down: http://127.0.0.1:1/v1/messages unreachable"),
        "{report}"
    );
    assert!(report.ends_with("2 of 4 checks failed\n"), "{report}");
}

/// The gateway trusts what any upstream's `ca_file` holds when it exports to
/// the collector, so the check does too.
#[tokio::test]
async fn a_collector_may_have_a_certificate_from_an_upstreams_ca_file() {
    let ca = wye_testkit::TestCa::generate();
    let dir = wye_testkit::TempDir::new("check-ca");
    std::fs::write(dir.join("ca.pem"), ca.ca_pem()).unwrap();
    let server = wye_testkit::spawn_upstream(
        |_req: http::Request<hyper::body::Incoming>| async {
            http::Response::new(http_body_util::Full::new(Bytes::new()))
        },
        Some(&ca),
        None,
    )
    .await;
    let config = |ca_file: &str| {
        Config::from_toml_str(&format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://{server}\"\n\
             provider_key = {{ env = \"PATH\" }}\n{ca_file}\
             [telemetry]\notlp_endpoint = \"https://{server}\"\n"
        ))
        .unwrap()
    };
    let (report, ok) = services(&config("ca_file = \"ca.pem\"\n"), &dir).await;
    assert!(ok, "{report}");
    let (report, _) = services(&config(""), &dir).await;
    assert!(report.contains("FAIL  telemetry: "), "{report}");
}

/// A `base_url` that is not the API's answers 404, which is found here and
/// not by the first request. The check costs nothing: it is empty and has no
/// key.
#[tokio::test]
async fn an_address_that_is_not_the_apis_is_a_problem() {
    let upstream = wye_testkit::spawn_upstream(
        |req: http::Request<hyper::body::Incoming>| async move {
            assert_eq!(req.method(), Method::POST);
            assert_eq!(req.headers()["content-length"], "0");
            assert!(req.headers().get("x-api-key").is_none());
            assert!(req.headers().get("authorization").is_none());
            let mut res = http::Response::new(http_body_util::Full::new(Bytes::new()));
            *res.status_mut() = match req.uri().path() {
                "/anthropic/v1/messages"
                | "/v1/chat/completions"
                | "/new/responses"
                | "/projects/p/locations/eu/publishers/anthropic/models/count-tokens:rawPredict" => {
                    StatusCode::UNAUTHORIZED
                }
                _ => StatusCode::NOT_FOUND,
            };
            res
        },
        None,
        None,
    )
    .await;
    let check = |provider: &str, path: &str| {
        let config = Config::from_toml_str(&format!(
            "[[upstreams]]\nprovider = \"{provider}\"\nbase_url = \"http://{upstream}{path}\"\n\
             provider_key = {{ env = \"PATH\" }}\n"
        ))
        .unwrap();
        async move { services(&config, Path::new(".")).await }
    };
    for (provider, path, asked) in [
        ("bedrock", "/anthropic", "/anthropic/v1/messages"),
        ("openai", "/v1", "/v1/chat/completions"),
        // A service with the Responses API alone.
        ("openai", "/new", "/new/responses"),
        (
            "vertex",
            "/projects/p/locations/eu",
            "/projects/p/locations/eu/publishers/anthropic/models/count-tokens:rawPredict",
        ),
    ] {
        let (report, ok) = check(provider, path).await;
        assert!(ok, "{report}");
        assert!(
            report.contains(&format!(
                "ok    upstream {provider}: http://{upstream}{asked} reachable"
            )),
            "{report}"
        );
        assert!(
            report.contains("(answered 401; any status but 404 will do)"),
            "{report}"
        );
        let header = if provider == "bedrock" {
            "(sent as x-api-key)\n"
        } else {
            "(sent as Authorization: Bearer)\n"
        };
        assert!(report.contains(header), "{report}");
    }
    for (provider, path, asked) in [
        ("bedrock", "", "/v1/messages"),
        ("openai", "", "/responses"),
    ] {
        let (report, ok) = check(provider, path).await;
        assert!(!ok, "{report}");
        assert!(
            report.contains(&format!(
                "FAIL  upstream {provider}: http://{upstream}{asked} answered 404: base_url must \
                 be the address the provider gives for its SDK, see {PROVIDERS_PAGE}"
            )),
            "{report}"
        );
    }
}

/// A provider on this machine without a key: nothing is missing.
#[tokio::test]
async fn no_key_is_no_problem_on_this_machine() {
    let config = Config::from_toml_str(
        "[[upstreams]]\nprovider = \"openai\"\nbase_url = \"http://127.0.0.1:1/v1\"\n",
    )
    .unwrap();
    let (report, _) = services(&config, Path::new(".")).await;
    assert!(
        report.contains("ok    upstream openai: no key, for a provider on this machine"),
        "{report}"
    );
}

/// A key file that other users can read lends them the key: `wye serve`
/// warns of it, and this check fails.
#[cfg(unix)]
#[tokio::test]
async fn a_key_file_open_to_others_is_a_problem() {
    use std::os::unix::fs::PermissionsExt;
    let dir = wye_testkit::TempDir::new("check-modes");
    let key = dir.join("key");
    std::fs::write(&key, "sk-test\n").unwrap();
    let team = dir.join("team");
    std::fs::write(&team, "search\n").unwrap();
    let headers = dir.join("otlp.headers");
    std::fs::write(&headers, "api-key=secret\n").unwrap();
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://127.0.0.1:1\"\nprovider_key = { file = \"key\" }\n\
         headers = { x-team = { file = \"team\" } }\n\
         [telemetry]\notlp_endpoint = \"http://127.0.0.1:1\"\notlp_headers = { file = \"otlp.headers\" }\n",
    )
    .unwrap();
    let chmod = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    for mode in [0o644, 0o640, 0o604, 0o620] {
        for file in [&key, &team, &headers] {
            chmod(file, mode);
        }
        let (report, ok) = services(&config, &dir).await;
        assert!(!ok, "{report}");
        let [key, team, headers] = [&key, &team, &headers].map(|path| path.display());
        assert!(
            report.contains(&format!(
                "FAIL  upstream anthropic: provider_key {key} is open to group \
                 or others (mode {mode:o}): chmod 600 {key}"
            )),
            "{report}"
        );
        assert!(
            report.contains(&format!(
                "FAIL  upstream anthropic: header x-team: {team} is open to group \
                 or others (mode {mode:o}): chmod 600 {team}"
            )),
            "{report}"
        );
        assert!(
            report.contains(&format!(
                "FAIL  telemetry: otlp_headers {headers} is open to group or others \
                 (mode {mode:o}): chmod 600 {headers}"
            )),
            "{report}"
        );
        assert_eq!(
            crate::startup::key_file_warnings(&config, &dir),
            [
                format!(
                    "provider_key {key} is open to group or others (mode {mode:o}): \
                     chmod 600 {key}"
                ),
                format!(
                    "headers {team} is open to group or others (mode {mode:o}): \
                     chmod 600 {team}"
                ),
                format!(
                    "telemetry.otlp_headers {headers} is open to group or others \
                     (mode {mode:o}): chmod 600 {headers}"
                ),
            ]
        );
    }
    for mode in [0o600, 0o400] {
        for file in [&key, &team, &headers] {
            chmod(file, mode);
        }
        let (report, _) = services(&config, &dir).await;
        assert!(
            report.contains("ok    upstream anthropic: provider key key read (sent as x-api-key)"),
            "{report}"
        );
        assert!(
            report.contains("ok    upstream anthropic: header x-team team read\n"),
            "{report}"
        );
        assert!(
            report.contains("ok    telemetry: OTLP headers otlp.headers read"),
            "{report}"
        );
        assert!(crate::startup::key_file_warnings(&config, &dir).is_empty());
    }
}

/// What's in front of a provider may need a header to know the way, so the
/// request has the ones that aren't secret.
#[tokio::test]
async fn headers_are_checked_and_the_plain_ones_sent() {
    let upstream = wye_testkit::spawn_upstream(
        |req: http::Request<hyper::body::Incoming>| async move {
            assert!(req.headers().get("x-token").is_none());
            let mut res = http::Response::new(http_body_util::Full::new(Bytes::new()));
            *res.status_mut() = match req.headers().get("x-route") {
                Some(route) if route == "anthropic" => StatusCode::UNAUTHORIZED,
                _ => StatusCode::NOT_FOUND,
            };
            res
        },
        None,
        None,
    )
    .await;
    let check = |token: &str| {
        let config = Config::from_toml_str(&format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://{upstream}\"\n\
             headers = {{ x-route = \"anthropic\", x-token = {{ env = \"{token}\" }} }}\n"
        ))
        .unwrap();
        async move { services(&config, Path::new(".")).await }
    };
    let (report, ok) = check("PATH").await;
    assert!(ok, "{report}");
    assert!(
        report.contains("ok    upstream anthropic: header x-token $PATH set\n"),
        "{report}"
    );
    assert!(!report.contains("x-route"), "{report}");
    let (report, _) = check("WYE_CHECK_SURELY_UNSET").await;
    assert!(
        report.contains(
            "FAIL  upstream anthropic: header x-token: environment variable \
             WYE_CHECK_SURELY_UNSET is not set"
        ),
        "{report}"
    );
}

/// Callers would find it out otherwise, all at once.
#[cfg(unix)]
#[test]
fn a_certificate_is_checked_with_its_dates_and_its_key() {
    use std::os::unix::fs::PermissionsExt;
    let ca = wye_testkit::TestCa::generate();
    let dir = wye_testkit::TempDir::new("check-certificate");
    let [cert, key] = ["cert.pem", "key.pem"].map(|name| dir.join(name));
    let save = |issued: (String, String), mode| {
        std::fs::write(&cert, issued.0).unwrap();
        std::fs::write(&key, issued.1).unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let files = Certificate {
        cert_file: "cert.pem".into(),
        key_file: "key.pem".into(),
    };
    let at = |date| {
        let shown = format!("{}/", dir.display());
        let shorter = |line: String| line.replace(&shown, "");
        certificate_of(&files, &dir, midnight(date).unwrap())
            .map(shorter)
            .map_err(shorter)
    };
    save(ca.issue(2020..2040), 0o600);
    assert_eq!(
        at("2030-01-01"),
        Ok(
            "server: the certificate is valid until 2040-01-01 00:00:00 UTC, for programs that \
             know its CA. If that is a public one, the file lacks the certificates in between"
                .to_owned()
        )
    );
    for (date, why) in [
        ("2019-12-31", "isn't valid before 2020-01-01 00:00:00 UTC"),
        ("2040-01-02", "was valid until 2040-01-01 00:00:00 UTC"),
    ] {
        assert_eq!(at(date), Err(format!("server.cert_file cert.pem {why}")));
    }
    save(ca.issue(2020..2040), 0o640);
    assert_eq!(
        at("2030-01-01"),
        Err(
            "server.key_file key.pem is open to group or others (mode 640): chmod 600 key.pem"
                .to_owned()
        )
    );
    save((ca.issue(2020..2040).0, ca.issue(2020..2040).1), 0o600);
    assert_eq!(
        at("2030-01-01"),
        Err(
            "server.key_file key.pem: it isn't the key of the first certificate in cert_file"
                .to_owned()
        )
    );
}

/// The command runs, since that alone shows whether it prints a key.
#[tokio::test]
async fn a_command_is_tried() {
    let dir = wye_testkit::TempDir::new("check-command");
    let entry = |id: &str, line: &str| {
        format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nid = \"{id}\"\n\
             base_url = \"http://127.0.0.1:1\"\nprovider_key = {{ command = \"{line}\" }}\n"
        )
    };
    let config = Config::from_toml_str(&format!(
        "{}{}[telemetry]\notlp_endpoint = \"http://127.0.0.1:1\"\n\
         otlp_headers = {{ command = \"echo api-key=x\", every = \"1h\" }}\n",
        entry("works", "touch ran; echo sk-test"),
        entry("fails", "echo sk-secret; exit 44"),
    ))
    .unwrap();
    let (report, _) = services(&config, &dir).await;
    assert!(dir.join("ran").exists());
    for line in [
        "ok    upstream works: provider key from a command (sent as x-api-key)\n",
        "FAIL  upstream fails: provider_key: the command failed (exit status: 44)\n",
        "ok    telemetry: OTLP headers from a command\n",
    ] {
        assert!(report.contains(line), "{line}{report}");
    }
}

/// A key is read as `wye serve` reads it: a file whose contents cannot be an
/// HTTP header fails here, and not first at the start.
#[tokio::test]
async fn a_key_serve_would_refuse_fails_the_check() {
    let dir = wye_testkit::TempDir::new("check");
    std::fs::write(dir.join("key"), "sk-\u{1}broken\n").unwrap();
    let config = Config::from_toml_str(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"http://127.0.0.1:1\"\nprovider_key = { file = \"key\" }\n",
    )
    .unwrap();
    let (report, ok) = services(&config, &dir).await;
    assert!(!ok, "{report}");
    assert!(
        report.contains(
            "FAIL  upstream anthropic: provider_key contains characters not allowed in an HTTP header"
        ),
        "{report}"
    );
}

/// An endpoint that takes the connection and never answers is unreachable
/// once the check's time is up, worded as `wye status` words it.
#[tokio::test(start_paused = true)]
async fn an_endpoint_that_never_answers_is_unreachable() {
    // Connections queue in the backlog, and nothing ever reads them.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = silent.local_addr().unwrap();
    let config = Config::from_toml_str(&format!(
        "[server]\nlisten = \"127.0.0.1:8080\"\n\
         [[upstreams]]\nprovider = \"anthropic\"\nid = \"silent\"\nbase_url = \"http://{addr}\"\nprovider_key = {{ env = \"PATH\" }}\n"
    ))
    .unwrap();
    let silent = config.routes.upstreams().next().unwrap();
    assert_eq!(
        reachable("silent", silent, Path::new("."), None).await,
        Err(format!(
            "silent: http://{addr}/v1/messages unreachable: no response within 5s"
        ))
    );
}

#[test]
fn the_keys_of_each_identity_provider_are_read() {
    use wye_testkit::jwt::{IdpKey, Publisher, jwks};

    let key = IdpKey::rs256();
    let publisher = Publisher::of(jwks(&[(&key, "a")]));
    let issuer = &publisher.issuer;
    let dir = wye_testkit::TempDir::new("check-issuer-keys");
    std::fs::write(dir.join("idp.jwks"), jwks(&[(&key, "a")])).unwrap();
    let config = Config::from_toml_str(&format!(
        "[[upstreams]]\nprovider = \"anthropic\"\nprovider_key = {{ env = \"UNUSED\" }}\n\
         [[auth.identity_providers]]\nissuer = \"{issuer}\"\naudience = \"wye\"\n\
         [[auth.identity_providers]]\nissuer = \"https://idp.example\"\naudience = \"wye\"\n\
         jwks_file = \"idp.jwks\"\n"
    ))
    .unwrap();
    let published = Ok(format!("auth: the keys of {issuer} can be read"));
    let in_file = Ok("auth: the keys of https://idp.example can be read".to_owned());
    let all = || key_sets(&config, &dir, None, |_| true);
    assert_eq!(all(), [published, in_file.clone()]);
    let offline = key_sets(&config, &dir, None, |keys| {
        matches!(keys, KeySource::File(_))
    });
    assert_eq!(offline, [in_file]);
    assert_eq!(publisher.reads(), 1);

    std::fs::remove_file(dir.join("idp.jwks")).unwrap();
    publisher.publish(None);
    let why = [
        format!("auth: can't read the keys of {issuer}: {issuer}/keys answered 503"),
        "auth.identity_providers.jwks_file ".to_owned(),
    ];
    let all = all();
    assert_eq!(all.len(), 2, "{all:?}");
    for (check, why) in all.into_iter().zip(why) {
        let error = check.unwrap_err();
        assert!(error.starts_with(&why), "{error}");
    }
}
