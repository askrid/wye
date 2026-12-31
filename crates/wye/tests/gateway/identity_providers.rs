//! Identity-provider tokens end to end: a JWKS file from the config, grants
//! checked before the upstream, the provider key forwarded instead.

use wye_testkit::{
    TempDir,
    jwt::{IdpKey, jwks},
};

use super::harness::*;

const ISS: &str = "https://token.actions.githubusercontent.com";

/// Gateway trusting `key` (kid `gh-1`) as a GitHub Actions-style issuer,
/// with subject `repository` and one grant for the `acme` owner.
async fn harness(key: &IdpKey) -> (Harness, mpsc::Receiver<HeaderMap>) {
    // Key sets are read once, at startup: the directory goes with this function.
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
