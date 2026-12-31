//! Identity-provider tokens: pinned algorithms, JWKS key sets, subject
//! claims, and grants.

use wye_testkit::jwt::{IdpKey, jwks};

use super::*;
use crate::config::{Algorithm, Grant, KeySource};

const ISS: &str = "https://idp.example.com";

fn issuer(algorithm: Algorithm, grants: Vec<Grant>) -> IdentityProvider {
    IdentityProvider {
        issuer: ISS.into(),
        audience: "wye-prod".into(),
        algorithm,
        keys: KeySource::File("idp.jwks".into()),
        subject_claim: "sub".into(),
        grants,
    }
}

fn grant(claim: &str, value: &str, models: &[&str]) -> Grant {
    Grant {
        claim: claim.into(),
        value: value.into(),
        models: patterns(models),
    }
}

/// A verifier trusting `key` (kid `idp-1`) for `issuer`.
fn verifier_for(key: &IdpKey, issuer: IdentityProvider) -> Verifier {
    let set = IssuerKeys::parse(jwks(&[(key, "idp-1")]).as_bytes(), issuer.algorithm).unwrap();
    Verifier::new(&auth(Vec::new(), vec![issuer]), [set])
}

fn claims(extra: &str) -> String {
    format!(
        r#"{{"iss":"{ISS}","aud":"wye-prod","sub":"user-1","iat":{NOW},"exp":{}{extra}}}"#,
        NOW + 600
    )
}

fn algorithm_of(key: &IdpKey) -> Algorithm {
    match key {
        IdpKey::Rs256(_) => Algorithm::Rs256,
        IdpKey::Es256(_) => Algorithm::Es256,
        IdpKey::EdDsa(_) => Algorithm::EdDsa,
    }
}

#[test]
fn each_algorithm_verifies_and_names_the_subject() {
    for key in [IdpKey::rs256(), IdpKey::es256(), IdpKey::ed25519()] {
        let v = verifier_for(&key, issuer(algorithm_of(&key), Vec::new()));
        let identity = v.verify(&key.token("idp-1", &claims("")), NOW).unwrap();
        assert_eq!(&*identity.subject, "user-1", "{}", key.alg());
        assert_eq!(identity.expires_at, Some(NOW + 600));
        assert_eq!(
            identity.models, None,
            "no grants: the configured list decides"
        );
        assert_eq!(identity.max_output_tokens, None);
    }
}

#[test]
fn the_algorithm_is_pinned_per_issuer() {
    let key = IdpKey::es256();
    let v = verifier_for(&key, issuer(Algorithm::Es256, Vec::new()));
    for alg in ["RS256", "HS256", "none", "EdDSA"] {
        let token = key.sign(&format!(r#"{{"alg":"{alg}","kid":"idp-1"}}"#), &claims(""));
        assert_eq!(
            v.verify(&token, NOW),
            Err(TokenError::UnsupportedAlgorithm),
            "{alg}"
        );
    }
}

#[test]
fn provider_headers_may_carry_extra_fields_but_not_crit() {
    let key = IdpKey::rs256();
    let v = verifier_for(&key, issuer(Algorithm::Rs256, Vec::new()));
    let x5t = key.sign(
        r#"{"typ":"JWT","alg":"RS256","x5t":"abc","kid":"idp-1"}"#,
        &claims(""),
    );
    assert!(v.verify(&x5t, NOW).is_ok());
    let escaped = key.sign(r#"{"alg":"RS256","kid":"idp\u002d1"}"#, &claims(""));
    assert!(v.verify(&escaped, NOW).is_ok());
    let crit = key.sign(
        r#"{"alg":"RS256","kid":"idp-1","crit":["exp"]}"#,
        &claims(""),
    );
    assert_eq!(v.verify(&crit, NOW), Err(TokenError::Malformed));
    let no_kid = key.sign(r#"{"alg":"RS256"}"#, &claims(""));
    assert_eq!(v.verify(&no_kid, NOW), Err(TokenError::UnknownKey));
}

#[test]
fn the_issuer_the_audience_and_the_times_are_checked() {
    let key = IdpKey::es256();
    let v = verifier_for(&key, issuer(Algorithm::Es256, Vec::new()));
    let token = |claims: &str| key.token("idp-1", claims);
    let exp = NOW + 600;
    let cases = [
        (
            format!(r#"{{"iss":"wye","aud":"wye-prod","sub":"u","iat":{NOW},"exp":{exp}}}"#),
            TokenError::WrongIssuer,
        ),
        (
            format!(r#"{{"iss":"{ISS}","aud":["other"],"sub":"u","iat":{NOW},"exp":{exp}}}"#),
            TokenError::WrongAudience,
        ),
        (
            format!(r#"{{"iss":"{ISS}","aud":"wye-prod","sub":"u","iat":{NOW},"exp":{NOW}}}"#),
            TokenError::Expired,
        ),
        (
            format!(
                r#"{{"iss":"{ISS}","aud":"wye-prod","sub":"u","iat":{NOW},"nbf":{},"exp":{exp}}}"#,
                NOW + 120
            ),
            TokenError::NotYetValid,
        ),
        (
            format!(
                r#"{{"iss":"{ISS}","aud":"wye-prod","sub":"u","iat":{},"exp":{exp}}}"#,
                NOW + 120
            ),
            TokenError::NotYetValid,
        ),
        (
            format!(r#"{{"iss":"{ISS}","aud":"wye-prod","sub":"u","exp":{exp}}}"#),
            TokenError::Malformed,
        ),
        (
            format!(r#"{{"iss":"{ISS}","aud":"wye-prod","sub":"u","iat":"{NOW}","exp":{exp}}}"#),
            TokenError::Malformed,
        ),
        (
            format!(r#"{{"iss":"{ISS}","aud":"wye-prod","iat":{NOW},"exp":{exp}}}"#),
            TokenError::MissingSubject,
        ),
        (
            format!(r#"{{"iss":"{ISS}","aud":"wye-prod","sub":"","iat":{NOW},"exp":{exp}}}"#),
            TokenError::MissingSubject,
        ),
    ];
    for (claims, expected) in cases {
        assert_eq!(v.verify(&token(&claims), NOW), Err(expected), "{claims}");
    }
    // One audience of several, and a clock that is 30 seconds ahead.
    let good = format!(
        r#"{{"iss":"{ISS}","aud":["x","wye-prod"],"sub":"u","iat":{},"exp":{exp}}}"#,
        NOW + 30
    );
    assert!(v.verify(&token(&good), NOW).is_ok());
    // A key with the right kid but not the configured one.
    let forged = IdpKey::es256().token("idp-1", &self::claims(""));
    assert_eq!(v.verify(&forged, NOW), Err(TokenError::BadSignature));
    // Someone else's claims under a signature that holds for others.
    let (alice, mallory) = (token(&self::claims("")), forged);
    let mut parts: Vec<&str> = alice.split('.').collect();
    parts[1] = mallory.split('.').nth(1).unwrap();
    assert!(v.verify(&parts.join("."), NOW).is_ok(), "the same claims");
    let claims = token(&self::claims(r#","sub":"mallory""#));
    parts[1] = claims.split('.').nth(1).unwrap();
    assert_eq!(
        v.verify(&parts.join("."), NOW),
        Err(TokenError::BadSignature)
    );
}

#[test]
fn what_is_no_jwt_is_malformed() {
    let v = verifier_for(&IdpKey::es256(), issuer(Algorithm::Es256, Vec::new()));
    for token in ["", "a", "a.b", "a.b.c.d", "!!.!!.!!", "e30.e30.e30"] {
        assert_eq!(
            v.verify(token, NOW),
            Err(TokenError::Malformed),
            "{token:?}"
        );
    }
}

#[test]
fn subject_comes_from_the_configured_claim() {
    let key = IdpKey::rs256();
    let mut iss = issuer(Algorithm::Rs256, Vec::new());
    iss.subject_claim = "email".into();
    let v = verifier_for(&key, iss);
    let with_email = key.token("idp-1", &claims(r#","email":"dev@example.com""#));
    assert_eq!(
        &*v.verify(&with_email, NOW).unwrap().subject,
        "dev@example.com"
    );
    let without = key.token("idp-1", &claims(""));
    assert_eq!(v.verify(&without, NOW), Err(TokenError::MissingSubject));
}

#[test]
fn grants_give_the_union_of_matching_models() {
    let key = IdpKey::es256();
    let grants = vec![
        grant("groups", "ml-team", &["claude-sonnet-*"]),
        grant("groups", "infra", &["claude-haiku-*"]),
        grant("repository", "org/app", &["claude-opus-4-1"]),
    ];
    let v = verifier_for(&key, issuer(Algorithm::Es256, grants));
    let models = |extra: &str| {
        v.verify(&key.token("idp-1", &claims(extra)), NOW)
            .unwrap()
            .models
            .iter()
            .flatten()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        models(r#","groups":["infra","ml-team","other"]"#),
        ["claude-sonnet-*", "claude-haiku-*"]
    );
    assert_eq!(models(r#","repository":"org/app""#), ["claude-opus-4-1"]);
    assert_eq!(models(r#","groups":"infra""#), ["claude-haiku-*"]);
    // Matching no grant leaves an empty list: no model is allowed.
    assert!(models(r#","groups":["other"]"#).is_empty());
    assert!(models("").is_empty());
    assert!(models(r#","groups":[1,true]"#).is_empty());
}

#[test]
fn provider_tokens_cannot_claim_wye_policy() {
    let key = IdpKey::rs256();
    let v = verifier_for(&key, issuer(Algorithm::Rs256, Vec::new()));
    let token = key.token(
        "idp-1",
        &claims(r#","models":["claude-opus-*"],"max_output_tokens":99"#),
    );
    let identity = v.verify(&token, NOW).unwrap();
    assert_eq!(identity.models, None);
    assert_eq!(identity.max_output_tokens, None);
}

#[test]
fn tokens_of_the_config_and_of_providers_can_be_mixed() {
    let key = IdpKey::ed25519();
    let set = IssuerKeys::parse(jwks(&[(&key, "idp-1")]).as_bytes(), Algorithm::EdDsa).unwrap();
    let provider = issuer(Algorithm::EdDsa, Vec::new());
    let both = auth(vec![entry("alice", "wye_a")], vec![provider]);
    let v = Verifier::new(&both, [set]);
    let subject = |token: &str| v.verify(token, NOW).map(|i| i.subject.to_string());
    assert_eq!(subject("wye_a"), Ok("alice".into()));
    assert_eq!(
        subject(&key.token("idp-1", &claims(""))),
        Ok("user-1".into())
    );
    // One that has been deleted is that, and no broken JWT.
    assert_eq!(subject("wye_b"), Err(TokenError::Unknown));
}

/// The tenants of Entra ID share their keys, so only `iss` tells them apart.
/// Others could use the same key id for different keys.
#[test]
fn a_key_counts_only_for_its_own_provider() {
    let (one, two) = (IdpKey::ed25519(), IdpKey::ed25519());
    let set = |keys: &[(&IdpKey, &str)]| {
        IssuerKeys::parse(jwks(keys).as_bytes(), Algorithm::EdDsa).unwrap()
    };
    let provider = |name: &str| IdentityProvider {
        issuer: name.into(),
        subject_claim: format!("{name}_user"),
        ..issuer(Algorithm::EdDsa, Vec::new())
    };
    let v = Verifier::new(
        &auth(Vec::new(), ["a", "b", "c"].map(provider).into()),
        [
            set(&[(&one, "shared")]),
            set(&[(&one, "shared"), (&two, "b-only")]),
            set(&[(&two, "shared")]),
        ],
    );
    let subject = |key: &IdpKey, kid: &str, iss: &str| {
        let claims = format!(
            r#"{{"iss":"{iss}","aud":"wye-prod","{iss}_user":"{iss}'s","iat":{NOW},"exp":{}}}"#,
            NOW + 600
        );
        let verified = v.verify(&key.token(kid, &claims), NOW);
        verified.map(|i| i.subject.to_string())
    };
    assert_eq!(subject(&one, "shared", "a"), Ok("a's".into()));
    assert_eq!(subject(&one, "shared", "b"), Ok("b's".into()));
    assert_eq!(subject(&two, "shared", "c"), Ok("c's".into()));
    assert_eq!(subject(&two, "b-only", "b"), Ok("b's".into()));
    for (key, kid, iss, why) in [
        (&two, "b-only", "a", TokenError::UnknownKey),
        (&two, "shared", "a", TokenError::BadSignature),
        (&one, "shared", "c", TokenError::BadSignature),
        (&one, "shared", "d", TokenError::WrongIssuer),
    ] {
        assert_eq!(subject(key, kid, iss), Err(why), "{kid} for {iss}");
    }
}

#[test]
fn key_sets_keep_only_signing_keys_for_the_algorithm() {
    let rsa = IdpKey::rs256();
    let ec = IdpKey::es256();
    let ed = IdpKey::ed25519();
    let enc = rsa.jwk("enc-1").replace(r#""use":"sig""#, r#""use":"enc""#);
    let other_alg = rsa
        .jwk("ps-1")
        .replace(r#""alg":"RS256""#, r#""alg":"PS256""#);
    let doc = format!(
        r#"{{"keys":[{},{},{},{enc},{other_alg},{{"kty":"oct","k":"c2VjcmV0"}}]}}"#,
        rsa.jwk("rsa-1"),
        ec.jwk("ec-1"),
        ed.jwk("ed-1"),
    );
    let ids = |alg| {
        IssuerKeys::parse(doc.as_bytes(), alg)
            .unwrap()
            .keys
            .iter()
            .map(|(kid, _)| kid.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(Algorithm::Rs256), ["rsa-1"]);
    assert_eq!(ids(Algorithm::Es256), ["ec-1"]);
    assert_eq!(ids(Algorithm::EdDsa), ["ed-1"]);
}

#[test]
fn unusable_key_sets_are_rejected() {
    let ec = IdpKey::es256();
    let parse = |doc: &str| IssuerKeys::parse(doc.as_bytes(), Algorithm::Es256).err();
    assert!(matches!(parse("{}"), Some(KeySetError::Json(_))));
    assert!(matches!(parse("not json"), Some(KeySetError::Json(_))));
    assert_eq!(
        parse(r#"{"keys":[]}"#),
        Some(KeySetError::NoUsableKey(Algorithm::Es256))
    );
    let no_kid = ec.jwk("x").replace(r#""kid":"x","#, "");
    assert_eq!(
        parse(&format!(r#"{{"keys":[{no_kid}]}}"#)),
        Some(KeySetError::MissingKid)
    );
    assert_eq!(
        parse(&jwks(&[(&ec, "a"), (&ec, "a")])),
        Some(KeySetError::DuplicateKid("a".into()))
    );
    let short = r#"{"keys":[{"kty":"EC","crv":"P-256","kid":"s","x":"AAAA","y":"AAAA"}]}"#;
    assert!(matches!(parse(short), Some(KeySetError::InvalidKey { .. })));
    let small_rsa = r#"{"keys":[{"kty":"RSA","kid":"r","n":"AQAB","e":"AQAB"}]}"#;
    assert!(matches!(
        IssuerKeys::parse(small_rsa.as_bytes(), Algorithm::Rs256),
        Err(KeySetError::InvalidKey { .. })
    ));
    let huge = format!(r#"{{"keys":[],"pad":"{}"}}"#, "a".repeat(1024 * 1024));
    assert_eq!(parse(&huge), Some(KeySetError::TooLarge));
    // The points of small order: 1, 4, 2 and 8. The first two are what
    // someone may write until there is a key.
    for weak in [
        "AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "7P_______________________________________38",
        "JuiVj8KyJ7BFw_SJ8u-Y8NXfrAXTxjM5sTgCiG1T_AU",
        "xxdqcD1N2E-6PAt2DRBnDyogU_osOczGTsf9d5KsA3o",
    ] {
        let set = format!(r#"{{"keys":[{{"kty":"OKP","crv":"Ed25519","kid":"w","x":"{weak}"}}]}}"#);
        assert_eq!(
            IssuerKeys::parse(set.as_bytes(), Algorithm::EdDsa)
                .unwrap_err()
                .to_string(),
            "key \"w\": it is no real key, anyone can sign for it"
        );
    }
}
