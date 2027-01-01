use super::*;
use crate::{config::Token, test_support::patterns};

const NOW: u64 = 1_800_000_000;

/// The config's entry for `token`, which belongs to `name`.
fn entry(name: &str, token: &str) -> Token {
    Token {
        name: name.into(),
        sha256: hash(token),
        expires_at: None,
        models: None,
        max_output_tokens: None,
    }
}

fn auth(tokens: Vec<Token>, identity_providers: Vec<IdentityProvider>) -> Auth {
    Auth {
        tokens,
        identity_providers,
        models: None,
        max_output_tokens: None,
    }
}

/// The hash is what `printf %s <token> | shasum -a 256` prints, so an entry
/// can be written without Wye.
#[test]
fn a_token_is_known_by_its_sha_256() {
    assert_eq!(
        hash("wye_a").to_string(),
        "af51bdb2629cd43623d80da34ac57d5c64d37821a7d3158b3d29404e23a54e03"
    );
}

#[test]
fn a_token_of_the_config_is_its_owners_and_has_its_limits() {
    let bot = Token {
        models: Some(patterns(&["claude-haiku-*"])),
        max_output_tokens: Some(4000),
        ..entry("support-bot", "wye_b")
    };
    // Two of one name, as while an old one is exchanged for a new one.
    let tokens = vec![entry("alice", "wye_a"), bot, entry("alice", "wye_a2")];
    let v = Verifier::new(&auth(tokens, Vec::new()), None);
    for token in ["wye_a", "wye_a2"] {
        let alice = v.verify(token, NOW).unwrap();
        assert_eq!(&*alice.subject, "alice");
        assert_eq!(
            (alice.models.as_deref(), alice.max_output_tokens),
            (None, None)
        );
        assert_eq!(alice.expires_at, None, "it ends with its entry only");
    }
    let bot = v.verify("wye_b", NOW).unwrap();
    assert_eq!(&*bot.subject, "support-bot");
    assert!(bot.models.as_ref().unwrap()[0].matches("claude-haiku-4-5"));
    assert_eq!(bot.max_output_tokens, Some(4000));

    // What the config says of a token doesn't let anybody in.
    let stolen = hash("wye_a").to_string();
    for token in [
        "", "wye_", "wye_c", "WYE_A", "wye_a ", "alice", "a.b.c", &stolen,
    ] {
        assert_eq!(v.verify(token, NOW), Err(TokenError::Unknown), "{token:?}");
    }
    assert_eq!(
        v.verify(&"a".repeat(MAX_TOKEN_BYTES + 1), NOW),
        Err(TokenError::TooLarge)
    );
}

#[test]
fn a_token_of_the_config_ends_when_its_entry_says() {
    let old = Token {
        expires_at: Some(NOW),
        ..entry("alice", "wye_a")
    };
    let v = Verifier::new(&auth(vec![old, entry("alice", "wye_a2")], Vec::new()), None);
    let last_second = v.verify("wye_a", NOW - 1).unwrap();
    assert_eq!(last_second.expires_at, Some(NOW));
    for now in [NOW, NOW + 1, u64::MAX] {
        assert_eq!(v.verify("wye_a", now), Err(TokenError::Expired), "{now}");
        assert!(v.verify("wye_a2", now).is_ok(), "her other token at {now}");
    }
}

mod jwt;
