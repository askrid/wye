use super::*;
use crate::{
    config::Config,
    test_support::{KEYED, config, patterns},
};

fn aliases() -> Aliases {
    config(
        "[[aliases]]\nname = \"coding\"\nmodel = \"claude-opus-5-5\"\n\
         when = [{ subjects = [\"canary-*\"], model = \"claude-sonnet-5-5\" }]\n",
    )
    .unwrap()
    .aliases
    .unwrap()
}

const NONE: BodyChecks<'static> = BodyChecks {
    api: Api::Messages,
    configured: None,
    granted: None,
    output_ceiling: None,
    aliases: None,
    route_reads_model: false,
    route_reads_stream: false,
};

/// The route to Anthropic's API that `upstreams` make.
fn route(upstreams: &str) -> Route {
    let config = Config::from_toml_str(upstreams).unwrap();
    config.routes.anthropic.unwrap()
}

/// An upstream at Vertex AI.
const VERTEX: &str = "[[upstreams]]\nprovider = \"vertex\"\nprovider_key = { env = \"V\" }\n\
    base_url = \"https://aiplatform.googleapis.com/v1/projects/p/locations/global\"\n";

#[test]
fn the_body_is_held_for_any_check_and_lexed_on_for_permissions_and_ceilings() {
    let holds = |checks: &BodyChecks<'_>| checks.hold(&headers(&[])).unwrap();
    assert!(!holds(&NONE));
    let aliases = aliases();
    let alias_only = BodyChecks {
        aliases: Some(&aliases),
        ..NONE
    };
    assert!(holds(&alias_only) && !alias_only.checks_rest());
    let routed = BodyChecks {
        route_reads_model: true,
        ..NONE
    };
    assert!(holds(&routed) && !routed.checks_rest());
    let haiku = patterns(&["claude-haiku-*"]);
    for checks in [
        BodyChecks {
            configured: Some(&haiku),
            ..NONE
        },
        BodyChecks {
            granted: Some(&haiku),
            ..NONE
        },
        BodyChecks {
            output_ceiling: Some(100),
            ..NONE
        },
    ] {
        assert!(holds(&checks) && checks.checks_rest(), "{checks:?}");
    }
}

/// Wye reads JSON alone. A form that nothing has to check goes on as it is,
/// whatever an alias or a route would have done with its model.
#[test]
fn a_form_goes_on_unread_or_not_at_all() {
    let aliases = aliases();
    let unchecked = BodyChecks {
        aliases: Some(&aliases),
        route_reads_model: true,
        ..NONE
    };
    let haiku = patterns(&["claude-haiku-*"]);
    let checked = BodyChecks {
        granted: Some(&haiku),
        ..unchecked
    };
    for (content_type, form) in [
        ("multipart/form-data; boundary=x", true),
        ("Multipart/Form-Data;boundary=x", true),
        ("multipart/mixed; boundary=x", false),
        ("application/json", false),
        ("form", false),
    ] {
        let sent = headers(&[("content-type", content_type)]);
        assert_eq!(unchecked.hold(&sent), Ok(!form), "{content_type}");
        let refusal = checked.hold(&sent).map_err(|refusal| refusal.status());
        assert_eq!(
            refusal,
            if form { Err(403) } else { Ok(true) },
            "{content_type}"
        );
    }
}

#[test]
fn only_endpoints_without_a_view_of_the_account_are_shared() {
    let known = crate::api::endpoint("/v1/embeddings").unwrap();
    let other = crate::api::other_endpoint("/v1/files", &headers(&[])).unwrap();
    let status = |endpoint, upgrade: &str, shared| {
        let sent = headers(&[("upgrade", upgrade)]);
        check_endpoint(endpoint, &sent, shared).map_err(|refusal| refusal.status())
    };
    for shared in [false, true] {
        assert_eq!(status(known, "h2c", shared), Ok(()));
        assert_eq!(status(other, "websocket", shared), Err(426));
        assert_eq!(status(other, "WebSocket", shared), Err(426));
    }
    assert_eq!(status(other, "h2c", false), Ok(()));
    assert_eq!(status(other, "h2c", true), Err(404));
}

#[test]
fn permissions_apply_to_the_resolved_model_and_name_the_sent_one() {
    let aliases = aliases();
    let sonnet = patterns(&["claude-sonnet-*"]);
    let checks = BodyChecks {
        configured: Some(&sonnet),
        aliases: Some(&aliases),
        ..NONE
    };
    let (name, model) = checks.resolve("coding", Some("canary-1")).unwrap();
    assert_eq!((&**name, &**model), ("coding", "claude-sonnet-5-5"));
    assert_eq!(checks.permit(model, "coding"), Ok(()));
    let (_, model) = checks.resolve("coding", None).unwrap();
    let refusal = checks.permit(model, "coding").unwrap_err();
    assert_eq!(refusal.status(), 403);
    assert_eq!(refusal.kind(), "permission_error");
    assert_eq!(
        refusal.to_string(),
        "this gateway token may not use the model \"coding\""
    );
    assert!(checks.resolve("claude-sonnet-5-5", None).is_none());
}

#[test]
fn a_token_value_is_final_when_read_and_a_missing_one_at_the_end() {
    let checks = BodyChecks {
        output_ceiling: Some(100),
        ..NONE
    };
    assert_eq!(checks.check_output_ceiling(Some(100), false), Ok(()));
    let refusal = checks.check_output_ceiling(Some(101), false).unwrap_err();
    assert_eq!(
        refusal.to_string(),
        "max_tokens 101 exceeds the output-token ceiling of 100"
    );
    // The OpenAI APIs let the field out; under a ceiling it is required,
    // once the whole body shows it is missing.
    let responses = BodyChecks {
        api: Api::Responses,
        ..checks
    };
    assert_eq!(responses.check_output_ceiling(None, false), Ok(()));
    let refusal = responses.check_output_ceiling(None, true).unwrap_err();
    assert_eq!(
        (refusal.status(), refusal.kind()),
        (403, "permission_error")
    );
    let free = BodyChecks {
        output_ceiling: None,
        ..responses
    };
    assert_eq!(free.check_output_ceiling(None, true), Ok(()));
}

/// Vertex AI has the model and `stream` in its addresses, so both are read
/// for it, and what has neither goes to another upstream or nowhere.
#[test]
fn a_request_goes_only_where_it_can_be_named() {
    let messages = crate::api::endpoint("/v1/messages").unwrap();
    let count = crate::api::endpoint("/v1/messages/count_tokens").unwrap();
    let vertex = route(VERTEX);
    let mixed = route(&format!("{VERTEX}{KEYED}"));
    let aside = route(&format!("{VERTEX}{KEYED}standby = true\n"));
    let first = |route: &Route, kind, model| {
        let ranking = choose(route, kind, b"s-1", model, model);
        ranking
            .map(|r| &*route.upstreams()[r.first()].id == "vertex")
            .map_err(|refusal| refusal.status())
    };
    for (route, other) in [(&vertex, Err(404)), (&mixed, Ok(false)), (&aside, Err(404))] {
        let checks = |endpoint| BodyChecks::new(None, None, None, None, endpoint, route);
        assert!(checks(messages).route_reads_model && checks(messages).route_reads_stream);
        assert!(checks(count).route_reads_model && !checks(count).route_reads_stream);
        assert_eq!(first(route, Kind::Other, None), other);
        let unnamed = other.map_err(|_| 400);
        assert_eq!(first(route, Kind::Limited, None), unnamed);
        assert!(first(route, Kind::Limited, Some("claude-opus-5-6")).is_ok());
    }
    let plain = route(KEYED);
    let checks = BodyChecks::new(None, None, None, None, messages, &plain);
    assert!(!checks.route_reads_model && !checks.route_reads_stream);
    // One list and a model that isn't on it.
    let listed = route(&format!("{KEYED}models = [\"claude-*\"]\n"));
    let refusal = choose(&listed, Kind::Limited, b"", Some("glm-5"), Some("cheap"));
    let message = refusal.unwrap_err().to_string();
    assert!(message.starts_with("no upstream serves the model \"cheap\""));
}

/// A value that nobody wants to know can't be the reason for a refusal, or for
/// holding a body.
#[test]
fn a_body_is_read_only_for_what_somebody_wants() {
    let odd: &[u8] = br#"{"model":"m","max_tokens":"many","stream":true"#;
    let read = |checks: BodyChecks<'_>, bytes| {
        let mut scanner = checks.scanner();
        scanner.feed(&odd[..bytes]);
        (scanner.is_complete(), scanner.error().is_some())
    };
    let (model, all) = (br#"{"model":"m""#.len(), odd.len());
    let limited = BodyChecks {
        output_ceiling: Some(1),
        ..NONE
    };
    let streamed = BodyChecks {
        route_reads_stream: true,
        ..NONE
    };
    assert_eq!(read(NONE, model), (true, false));
    assert_eq!(read(NONE, all), (true, false));
    assert_eq!(read(limited, all), (true, true));
    assert_eq!(read(streamed, model), (false, false));
    assert_eq!(read(streamed, all), (true, false));
}

#[test]
fn the_ceiling_is_the_stricter_one_and_only_where_a_field_limits_the_output() {
    let route = route(KEYED);
    let endpoint = |path| crate::api::endpoint(path).unwrap();
    let checks = |configured, path| {
        BodyChecks::new(None, configured, None, None, endpoint(path), &route).output_ceiling
    };
    assert_eq!(checks(Some(100), "/v1/messages"), Some(100));
    assert_eq!(checks(Some(100), "/v1/embeddings"), None);
    assert_eq!(checks(Some(100), "/v1/messages/count_tokens"), None);
    assert_eq!(checks(None, "/v1/messages"), None);
    let with_token = |configured, granted| {
        let identity = Identity {
            subject: "alice".into(),
            expires_at: None,
            models: None,
            max_output_tokens: Some(granted),
        };
        BodyChecks::new(
            None,
            Some(configured),
            None,
            Some(&identity),
            endpoint("/v1/messages"),
            &route,
        )
        .output_ceiling
    };
    assert_eq!(with_token(100, 50), Some(50));
    assert_eq!(with_token(50, 100), Some(50));
}

fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.append(*name, value.parse().unwrap());
    }
    headers
}

#[test]
fn a_local_client_names_a_loopback_host_with_or_without_a_port() {
    for host in [
        "localhost",
        "localhost:8080",
        "LOCALHOST:8080",
        "127.0.0.1",
        "127.0.0.1:8080",
        "[::1]",
        "[::1]:8080",
    ] {
        assert_eq!(
            check_local_client(&headers(&[("host", host)])),
            Ok(()),
            "{host}"
        );
    }
}

/// DNS rebinding: the attacker's name resolves to loopback, and the browser
/// sends that name in `Host`.
#[test]
fn any_other_host_is_refused_as_a_web_page() {
    for host in [
        "evil.example",
        "evil.example:8080",
        "localhost.evil.example:8080",
        "127.0.0.1.nip.io:8080",
        "192.168.1.10:8080",
        "[::2]:8080",
        "::1",
        "[::1]x",
        "[::1",
        "localhost:80a",
        "",
    ] {
        assert_eq!(
            check_local_client(&headers(&[("host", host)])),
            Err(Refusal::WebPage),
            "{host:?}"
        );
    }
    assert_eq!(check_local_client(&HeaderMap::new()), Err(Refusal::WebPage));
}

#[test]
fn an_origin_or_a_cross_site_fetch_is_refused_even_on_a_loopback_host() {
    let host = ("host", "127.0.0.1:8080");
    for page in [
        ("origin", "http://evil.example"),
        ("origin", "null"),
        ("origin", "http://localhost:8080"),
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-site", "same-site"),
        ("sec-fetch-site", "same-origin"),
    ] {
        let refused = check_local_client(&headers(&[host, page]));
        assert_eq!(refused, Err(Refusal::WebPage), "{page:?}");
        assert_eq!(refused.unwrap_err().status(), 403);
    }
    // A navigation the user typed sends `none`.
    assert_eq!(
        check_local_client(&headers(&[host, ("sec-fetch-site", "none")])),
        Ok(())
    );
    assert_eq!(
        check_local_client(&headers(&[
            host,
            ("sec-fetch-site", "none"),
            ("sec-fetch-site", "cross-site")
        ])),
        Err(Refusal::WebPage)
    );
}
