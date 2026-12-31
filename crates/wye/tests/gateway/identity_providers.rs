//! Identity-provider tokens end to end: keys from a file or from the provider,
//! grants checked before the upstream, the provider key forwarded instead.

use wye_testkit::{
    TempDir,
    jwt::{IdpKey, Publisher, jwks},
};

use super::{
    cli::{Running, listens_on, wye},
    harness::*,
};

const ISS: &str = "https://token.actions.githubusercontent.com";

/// Gateway trusting `key` (kid `gh-1`) as a GitHub Actions-style issuer,
/// with subject `repository` and one grant for the `acme` owner.
async fn harness(key: &IdpKey) -> (Harness, mpsc::Receiver<HeaderMap>) {
    // Key sets are read once, here: the directory goes with this function.
    let dir = TempDir::new("idp");
    let jwks_file = dir.join(format!("{}.jwks", key.alg()));
    std::fs::write(&jwks_file, jwks(&[(key, "gh-1")])).unwrap();
    let auth = format!(
        "\n[auth]\n\
         [[auth.identity_providers]]\nissuer = \"{ISS}\"\naudience = \"wye-prod\"\nalgorithm = \"{}\"\n\
         jwks_file = \"{}\"\nsubject_claim = \"repository\"\n\
         [[auth.identity_providers.grants]]\nclaim = \"repository_owner\"\nvalue = \"acme\"\n\
         models = [\"claude-haiku-*\"]",
        key.alg(),
        jwks_file.display()
    );
    Harness::recorded(|seen| seen.headers, &auth).await
}

/// What a job in a repository of `owner` gets, for five minutes from now on.
fn claims(owner: &str) -> String {
    claims_at(owner, now())
}

fn claims_at(owner: &str, iat: u64) -> String {
    format!(
        r#"{{"iss":"{ISS}","aud":"wye-prod","sub":"repo:{owner}/app:ref:refs/heads/main","repository":"{owner}/app","repository_owner":"{owner}","iat":{iat},"exp":{}}}"#,
        iat + 300
    )
}

const HAIKU: &str = r#"{"model":"claude-haiku-4-5","max_tokens":1,"messages":[]}"#;
const OPUS: &str = r#"{"model":"claude-opus-4-1","max_tokens":1,"messages":[]}"#;

#[tokio::test]
async fn granted_provider_token_reaches_upstream_with_the_provider_key() {
    for key in [IdpKey::rs256(), IdpKey::es256()] {
        let (h, mut seen) = harness(&key).await;
        let t = key.token("gh-1", &claims("acme"));
        let res = h.send(bearer(&t), HAIKU).await;
        assert_eq!(res.status(), StatusCode::OK, "{}", key.alg());
        let headers = seen.recv().await.unwrap();
        assert_eq!(headers["x-api-key"], PROVIDER_KEY);
        assert!(headers.get("authorization").is_none());
        assert_eq!(h.usage_record().await["subject"], "acme/app");

        // A model outside the grant is refused before the upstream.
        let res = h.send(bearer(&t), OPUS).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
        assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 1);
    }
}

#[tokio::test]
async fn ungranted_expired_or_foreign_provider_tokens_never_reach_upstream() {
    let key = IdpKey::rs256();
    let (h, _seen) = harness(&key).await;
    // Valid, but matching no grant: no model is allowed.
    let other_owner = key.token("gh-1", &claims("someone-else"));
    let res = h.send(bearer(&other_owner), HAIKU).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    // Too old, signed by another key under the same kid, or with the algorithm
    // swapped.
    let forged = IdpKey::rs256_other();
    for t in [
        key.token("gh-1", &claims_at("acme", now() - 301)),
        forged.token("gh-1", &claims("acme")),
        key.sign(r#"{"alg":"ES256","kid":"gh-1"}"#, &claims("acme")),
        key.sign(r#"{"alg":"none","kid":"gh-1"}"#, &claims("acme")),
    ] {
        let res = h.send(bearer(&t), HAIKU).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    }
    assert_eq!(h.upstream_hits.load(Ordering::Relaxed), 0);
}

/// The real program, which reads the keys before it listens.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_provider_publishes_its_keys_for_the_gateway() {
    let key = IdpKey::rs256();
    let publisher = Publisher::of(jwks(&[(&key, "a")]));
    let issuer = &publisher.issuer;
    let (upstream, _) = spawn_counted(ok()).await;
    let dir = TempDir::new("published");
    let config = dir.join("wye.toml");
    let sections = format!(
        "{}[[auth.identity_providers]]\nissuer = \"{issuer}\"\naudience = \"wye\"\n",
        self::upstream(upstream, "")
    );
    std::fs::write(&config, self::config("", &sections)).unwrap();
    let mut serve = wye();
    serve
        .arg("serve")
        .env("WYE_HOME", &*dir)
        .env("UNUSED", PROVIDER_KEY);
    let (now, sub) = (now(), "alice");
    let claims = format!(
        r#"{{"iss":"{issuer}","aud":"wye","sub":"{sub}","iat":{now},"exp":{}}}"#,
        now + 300
    );
    let token = key.token("a", &claims);
    // The runtime goes on, since it serves the upstream.
    tokio::task::block_in_place(|| {
        let mut running = Running::spawn(serve);
        let mut said = running.stderr_lines();
        let gateway = listens_on(&said.next().unwrap());
        let status = |token: &str| {
            let mut stream = std::net::TcpStream::connect(gateway).unwrap();
            let request = format!(
                "POST /v1/messages HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\
                 authorization: Bearer {token}\r\ncontent-length: 2\r\n\r\n{{}}"
            );
            std::io::Write::write_all(&mut stream, request.as_bytes()).unwrap();
            let mut answer = String::new();
            std::io::Read::read_to_string(&mut stream, &mut answer).unwrap();
            answer.lines().next().unwrap().to_owned()
        };
        assert_eq!(status(&token), "HTTP/1.1 200 OK");
        assert_eq!(status("a.b.c"), "HTTP/1.1 401 Unauthorized");
        assert_eq!(publisher.reads(), 1, "before the first request");

        std::fs::write(dir.join("request.json"), HAIKU).unwrap();
        let explain = |token: &str| {
            let mut explain = wye();
            explain
                .args(["explain", "request.json"])
                .current_dir(&*dir)
                .env("WYE_HOME", &*dir)
                .env("WYE_TOKEN", token);
            let output = explain.output().unwrap();
            String::from_utf8(output.stdout).unwrap()
        };
        let explained = explain(&token);
        assert!(explained.contains(sub), "{explained}");
        assert_eq!(publisher.reads(), 2);
        // Wye's own tokens have nothing to do with it.
        let explained = explain("wye_other");
        assert!(explained.contains("401"), "{explained}");
        let mut offline = wye();
        offline.args(["check", "--offline"]).env("WYE_HOME", &*dir);
        let checked = String::from_utf8(offline.output().unwrap().stdout).unwrap();
        assert!(checked.ends_with("1 check passed\n"), "{checked}");
        assert_eq!(publisher.reads(), 2);

        // A change applies with the keys that the gateway has.
        publisher.publish(None);
        let mut added = wye();
        added.args(["token", "bob"]).env("WYE_HOME", &*dir);
        assert!(added.output().unwrap().status.success());
        let applies = said.next().unwrap();
        assert!(applies.ends_with(" applies from now on"), "{applies}");
        assert_eq!(status(&token), "HTTP/1.1 200 OK");
    });
}
