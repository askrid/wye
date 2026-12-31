//! The policy tests of `wye check`: sample requests, committed next to the
//! config with the decision each should get, so a change that reroutes or
//! refuses traffic fails CI.
//!
//! Each `<name>.json` in the directory is a request body, and
//! `<name>.expect.toml` states the decision:
//!
//! ```toml
//! decision = "refuse"        # or "forward"
//! status = 403               # optional, for a refusal
//! error = "permission_error" # optional, for a refusal
//! model = "claude-opus-5-5"  # optional: the model it runs on, after aliases
//! upstream = "team-a"        # optional: the route upstream it goes to
//! endpoint = "/v1/messages"  # optional, the default
//! session = "s-1"            # optional client session id
//! token = "alice"            # optional: whose token of the config it has
//! ```
//!
//! For a token of an identity provider, a table has the claims that count, and
//! the grants of the config apply to them:
//!
//! ```toml
//! [token]
//! iss = "https://acme.okta.com"
//! email = "sam@acme.example"
//! groups = ["contractors"]
//! ```
//!
//! The token itself is in neither, so its hash, signature and times aren't
//! checked. All that follows is what the server does.

use std::{collections::BTreeSet, path::Path};

use gateway_core::{
    config::{Config, Token},
    token::Identity,
};
use http::{HeaderMap, HeaderValue};
use serde::Deserialize;
use serde_json::Value;

use super::Check;
use crate::{
    cli::{
        explain::{CallerToken, explain},
        files,
    },
    usage_log::CLAUDE_CODE_SESSION_ID,
};

/// A case's `<name>.expect.toml`, as the module docs describe it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expect {
    decision: Decision,
    status: Option<u16>,
    error: Option<String>,
    model: Option<String>,
    upstream: Option<String>,
    endpoint: Option<String>,
    session: Option<String>,
    token: Option<Value>,
}

/// What the gateway does with a request.
#[derive(Deserialize, PartialEq, Eq, Debug, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Decision {
    Forward,
    Refuse,
}

/// Every case in `dir` at Unix time `now`; none if there is no such
/// directory.
pub fn run(config: &Config, dir: &Path, now: u64) -> Result<Vec<Check>, String> {
    let cases = match case_names(dir) {
        Ok(cases) => cases,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
        Err(e) => return Err(format!("cannot read {}: {e}", dir.display())),
    };
    let check = |name: &String| match run_case(config, dir, name, now) {
        Ok(()) => Ok(format!("policy test {name}")),
        Err(why) => Err(format!("policy test {name}: {why}")),
    };
    Ok(cases.iter().map(check).collect())
}

/// The names of the cases in `dir`, in order. Either of a case's two files
/// names it, so one that has lost the other fails.
fn case_names(dir: &Path) -> std::io::Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for entry in std::fs::read_dir(dir)? {
        let file = entry?.file_name().to_string_lossy().into_owned();
        let name = file
            .strip_suffix(".json")
            .or(file.strip_suffix(".expect.toml"));
        names.extend(name.map(str::to_owned));
    }
    Ok(names)
}

/// Checks the case `name` of `dir` against `config`; the error says what
/// came instead.
fn run_case(config: &Config, dir: &Path, name: &str, now: u64) -> Result<(), String> {
    let cannot_read = |path: &Path, e| format!("cannot read {}: {e}", path.display());
    let expect_path = dir.join(format!("{name}.expect.toml"));
    let text = std::fs::read_to_string(&expect_path).map_err(|e| cannot_read(&expect_path, e))?;
    let expect: Expect = files::named(&expect_path, toml::from_str(&text))?;
    let request = dir.join(format!("{name}.json"));
    let body = std::fs::read(&request).map_err(|e| cannot_read(&request, e))?;
    let caller = match &expect.token {
        None => CallerToken::None,
        Some(token) => CallerToken::Trusted(owner(config, token)?),
    };
    let path = expect.endpoint.as_deref().unwrap_or("/v1/messages");
    let mut headers = HeaderMap::new();
    if let Some(session) = &expect.session {
        let id = HeaderValue::from_str(session)
            .map_err(|_| format!("session {session:?} is not a header value"))?;
        headers.insert(CLAUDE_CODE_SESSION_ID, id);
    }
    let result = explain(config, path, caller, &headers, &body, now, &[]);
    let got = match &result.refused {
        Some(_) => Decision::Refuse,
        None => Decision::Forward,
    };
    let explain_tail = || result.steps.last().cloned().unwrap_or_default();
    if got != expect.decision {
        let expected = match expect.decision {
            Decision::Forward => "forward",
            Decision::Refuse => "refuse",
        };
        return Err(format!(
            "expected decision {expected}, got {}",
            explain_tail()
        ));
    }
    if let Some(model) = &expect.model
        && result.model.as_ref() != Some(model)
    {
        return Err(format!(
            "expected model {model}, got {}",
            result
                .model
                .as_deref()
                .unwrap_or("none (the body was not read)")
        ));
    }
    if let Some(upstream) = &expect.upstream
        && result.upstream.as_ref() != Some(upstream)
    {
        return Err(format!(
            "expected upstream {upstream}, got {}",
            result.upstream.as_deref().unwrap_or("none")
        ));
    }
    // A request that goes on has neither: the provider answers it.
    let refused = result.refused.as_ref();
    if let Some(want) = expect.status
        && refused.is_none_or(|(status, _, _)| want != *status)
    {
        return Err(format!("expected status {want}, got {}", explain_tail()));
    }
    if let Some(want) = expect.error.as_deref()
        && refused.is_none_or(|(_, kind, _)| want != *kind)
    {
        return Err(format!("expected error {want}, got {}", explain_tail()));
    }
    Ok(())
}

/// Whose token a case has, and what it allows: one of the config's by its
/// name, or an identity provider's by its claims.
fn owner(config: &Config, token: &Value) -> Result<Identity, String> {
    let auth = config
        .auth
        .as_ref()
        .ok_or("the config has no [auth], so no tokens")?;
    match token {
        Value::String(name) => auth
            .tokens
            .iter()
            .find(|token| token.name == *name)
            .map(Token::identity)
            .ok_or_else(|| format!("no token in [[auth.tokens]] is {name}'s")),
        Value::Object(claims) => {
            let issuer = claims.get("iss").and_then(Value::as_str);
            auth.identity_providers
                .iter()
                .find(|idp| Some(idp.issuer.as_str()) == issuer)
                .ok_or(
                    "[token] needs the iss of an identity provider in the config; one of your own \
                     tokens goes by its name, as in token = \"alice\"",
                )?
                .identity(claims)
                .map_err(|e| e.to_string())
        }
        _ => Err("token is a name from [[auth.tokens]], or a table of claims".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// The report on every case in `dir`, and whether all of them pass.
    fn policy_tests(config: &Config, dir: &Path) -> (String, bool) {
        super::super::report(&run(config, dir, 0).unwrap())
    }

    /// A gateway for `ci`, whose token is for Haiku, and for whoever signs in
    /// at `https://idp.example`, where the group `eng` gets Opus.
    fn config() -> Config {
        let hash = "0f".repeat(32);
        Config::from_toml_str(&format!(
            r#"
            [[upstreams]]
            provider = "anthropic"
            provider_key = {{ env = "K" }}
            [auth]
            models = ["claude-*"]
            [[auth.tokens]]
            name = "ci"
            sha256 = "{hash}"
            models = ["claude-haiku-*"]
            [[auth.identity_providers]]
            issuer = "https://idp.example"
            audience = "wye"
            algorithm = "RS256"
            jwks_file = "idp.jwks"
            subject_claim = "email"
            [[auth.identity_providers.grants]]
            claim = "groups"
            value = "eng"
            models = ["claude-opus-*"]
            "#
        ))
        .unwrap()
    }

    /// A case's token is one of the config's, or has what an identity provider
    /// says, and gets what the config gives to either.
    #[test]
    fn a_case_has_the_token_of_someone_the_config_knows() {
        let dir = wye_testkit::TempDir::new("policy-token");
        let case = |model: &str, expect: &str| {
            std::fs::write(dir.join("a.json"), format!(r#"{{"model":"{model}"}}"#)).unwrap();
            std::fs::write(dir.join("a.expect.toml"), expect).unwrap();
            policy_tests(&config(), &dir).0
        };
        let idp = |claims: &str| {
            format!("decision = \"forward\"\n[token]\niss = \"https://idp.example\"\n{claims}")
        };
        let anna = "email = \"anna@corp.example\"\n";
        for (model, expect) in [
            (
                "claude-haiku-4-5",
                "decision = \"forward\"\ntoken = \"ci\"".to_owned(),
            ),
            (
                "claude-opus-5-5",
                "decision = \"refuse\"\ntoken = \"ci\"".to_owned(),
            ),
            (
                "claude-opus-5-5",
                idp(&format!("{anna}groups = [\"all\", \"eng\"]")),
            ),
            (
                "claude-opus-5-5",
                idp(&format!("{anna}groups = [\"all\"]")).replace("forward", "refuse"),
            ),
        ] {
            let report = case(model, &expect);
            assert_eq!(report, "ok    policy test a\n1 check passed\n", "{expect}");
        }
        for (expect, why) in [
            (
                "decision = \"forward\"\ntoken = \"bob\"".to_owned(),
                "no token in [[auth.tokens]] is bob's",
            ),
            (idp("groups = [\"eng\"]"), "token lacks its subject claim"),
            (
                idp(anna).replace("idp.example", "elsewhere.example"),
                "[token] needs the iss of an identity provider in the config; one of your own \
                 tokens goes by its name, as in token = \"alice\"",
            ),
            (
                "decision = \"forward\"\n[token]\nsubject = \"ci\"".to_owned(),
                "[token] needs the iss of an identity provider in the config; one of your own \
                 tokens goes by its name, as in token = \"alice\"",
            ),
            (
                "decision = \"forward\"\ntoken = 1".to_owned(),
                "token is a name from [[auth.tokens]], or a table of claims",
            ),
        ] {
            let report = case("claude-opus-5-5", &expect);
            assert!(
                report.contains(&format!("FAIL  policy test a: {why}")),
                "{expect}: {report}"
            );
        }
    }

    #[test]
    fn reports_passing_and_failing_cases() {
        let dir = wye_testkit::TempDir::new("policy");
        let config = config();
        let case = |name: &str, body: &str, expect: &str| {
            std::fs::write(dir.join(format!("{name}.json")), body).unwrap();
            std::fs::write(dir.join(format!("{name}.expect.toml")), expect).unwrap();
        };
        let haiku_only = "token = \"ci\"";
        case(
            "a-haiku",
            r#"{"model":"claude-haiku-4-5"}"#,
            &format!("decision = \"forward\"\nmodel = \"claude-haiku-4-5\"\n{haiku_only}"),
        );
        case(
            "e-model",
            r#"{"model":"claude-haiku-4-5"}"#,
            &format!("decision = \"forward\"\nmodel = \"claude-opus-5-5\"\n{haiku_only}"),
        );
        case(
            "b-sonnet",
            r#"{"model":"claude-sonnet-4-5"}"#,
            &format!(
                "decision = \"refuse\"\nstatus = 403\nerror = \"permission_error\"\n{haiku_only}"
            ),
        );
        case(
            "c-anonymous",
            r#"{"model":"x"}"#,
            "decision = \"refuse\"\nstatus = 401",
        );
        case(
            "d-wrong",
            r#"{"model":"gpt-5"}"#,
            "decision = \"forward\"\ntoken = \"ci\"",
        );
        let (report, passed) = policy_tests(&config, &dir);
        assert!(!passed, "{report}");
        assert!(report.contains("ok    policy test a-haiku"), "{report}");
        assert!(report.contains("ok    policy test b-sonnet"), "{report}");
        assert!(report.contains("ok    policy test c-anonymous"), "{report}");
        assert!(
            report.contains(
                "FAIL  policy test d-wrong: expected decision forward, got decision: refuse 403"
            ),
            "{report}"
        );
        assert!(
            report.contains(
                "FAIL  policy test e-model: expected model claude-opus-5-5, got claude-haiku-4-5"
            ),
            "{report}"
        );
        assert!(report.ends_with("2 of 5 checks failed\n"), "{report}");
    }

    #[test]
    fn checks_the_upstream_a_session_reaches() {
        let dir = wye_testkit::TempDir::new("policy-route");
        let config = Config::from_toml_str(
            "[server]\nlisten = \"127.0.0.1:8080\"\n\
             [[upstreams]]\nprovider = \"anthropic\"\nid = \"team-a\"\nbase_url = \"https://api.anthropic.com\"\nprovider_key = { env = \"A\" }\n\
             [[upstreams]]\nprovider = \"anthropic\"\nid = \"team-b\"\nbase_url = \"https://api.anthropic.com\"\nprovider_key = { env = \"B\" }\n",
        )
        .unwrap();
        let route = config.routes.anthropic.as_ref().unwrap();
        let picked = route.rank(b"s-1", None).unwrap().first();
        let (right, wrong) = if &*route.upstreams()[picked].id == "team-a" {
            ("team-a", "team-b")
        } else {
            ("team-b", "team-a")
        };
        for (name, upstream) in [("a-right", right), ("b-wrong", wrong)] {
            std::fs::write(dir.join(format!("{name}.json")), "{}").unwrap();
            std::fs::write(
                dir.join(format!("{name}.expect.toml")),
                format!("decision = \"forward\"\nsession = \"s-1\"\nupstream = \"{upstream}\""),
            )
            .unwrap();
        }
        let (report, passed) = policy_tests(&config, &dir);
        assert!(!passed, "{report}");
        assert!(report.contains("ok    policy test a-right"), "{report}");
        assert!(
            report.contains(&format!(
                "FAIL  policy test b-wrong: expected upstream {wrong}, got {right}"
            )),
            "{report}"
        );
    }

    /// A refusal with another status or error than expected names both as
    /// written, not as Rust debug output.
    #[test]
    fn a_wrong_refusal_names_the_status_and_error_expected() {
        let dir = wye_testkit::TempDir::new("policy-refusal");
        let config = config();
        // Without a gateway token, the request is refused with 401.
        let token = "token = \"ci\"";
        for (name, expect) in [
            ("a-status", "\"refuse\"\nstatus = 403".to_owned()),
            (
                "b-error",
                "\"refuse\"\nerror = \"permission_error\"".to_owned(),
            ),
            ("c-goes-on", format!("\"forward\"\nstatus = 403\n{token}")),
            ("d-goes-on", format!("\"forward\"\nerror = \"x\"\n{token}")),
        ] {
            let request = r#"{"model":"claude-haiku-4-5"}"#;
            std::fs::write(dir.join(format!("{name}.json")), request).unwrap();
            std::fs::write(
                dir.join(format!("{name}.expect.toml")),
                format!("decision = {expect}\n"),
            )
            .unwrap();
        }
        let (report, _) = policy_tests(&config, &dir);
        for line in [
            "FAIL  policy test a-status: expected status 403, got decision: refuse 401 ",
            "FAIL  policy test b-error: expected error permission_error, got decision: refuse 401 ",
            "FAIL  policy test c-goes-on: expected status 403, got decision: forward\n",
            "FAIL  policy test d-goes-on: expected error x, got decision: forward\n",
        ] {
            assert!(report.contains(line), "{line}\n---\n{report}");
        }
    }

    /// A case whose files cannot be read fails, naming the file: one of the
    /// two that is gone doesn't take the case along.
    #[test]
    fn a_case_it_cannot_read_names_the_file() {
        let dir = wye_testkit::TempDir::new("policy-unreadable");
        let config = Config::from_toml_str(
            "[server]\nlisten = \"127.0.0.1:8080\"\n\
             [[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\nprovider_key = { env = \"K\" }\n",
        )
        .unwrap();
        // A request that is a directory, one without its expectation, and an
        // expectation without its request.
        let forward = "decision = \"forward\"\n";
        std::fs::create_dir(dir.join("a-dir.json")).unwrap();
        std::fs::write(dir.join("a-dir.expect.toml"), forward).unwrap();
        std::fs::write(dir.join("b-alone.json"), "{}").unwrap();
        std::fs::write(dir.join("c-lost.expect.toml"), forward).unwrap();
        std::fs::write(dir.join("README.md"), "").unwrap();
        let (report, passed) = policy_tests(&config, &dir);
        assert!(!passed, "{report}");
        assert!(report.ends_with("3 of 3 checks failed\n"), "{report}");
        for (name, file) in [
            ("a-dir", "a-dir.json"),
            ("b-alone", "b-alone.expect.toml"),
            ("c-lost", "c-lost.json"),
        ] {
            let shown = dir.join(file).display().to_string();
            assert!(
                report.contains(&format!("FAIL  policy test {name}: cannot read {shown}: ")),
                "{report}"
            );
        }
    }
}
