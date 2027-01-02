//! `[auth]`: tokens, identity providers, and what they may use.

use super::*;

/// A keyed upstream and `[auth]` with `lines`.
fn with_auth(lines: &str) -> Result<Auth, ConfigError> {
    config(&format!("[auth]\n{lines}")).map(|config| config.auth.unwrap())
}

#[test]
fn a_token_lets_other_machines_in() {
    let open = |auth: &str| {
        Config::from_toml_str(&format!(
            "[server]\nlisten = \"0.0.0.0:8080\"\n[[upstreams]]\nprovider = \"anthropic\"\n\
             provider_key = {{ env = \"K\" }}\n{auth}"
        ))
    };
    let auth = open(TOKEN).unwrap().auth.unwrap();
    let expected = Token {
        name: "alice".into(),
        sha256: crate::token::hash("wye_a"),
        expires_at: None,
        models: None,
        max_output_tokens: None,
    };
    assert_eq!(auth.tokens, [expected]);
    assert_eq!(
        open("").unwrap_err().to_string(),
        "server.listen: 0.0.0.0:8080 is not a loopback address, so callers need tokens; make one \
         with `wye token <name>`"
    );
    assert_eq!(
        open("[auth]").unwrap_err().to_string(),
        "auth: nobody could use the gateway; make a token with `wye token <name>`, or add an \
         identity provider as [[auth.identity_providers]]"
    );
}

/// `wye token`, which the errors about tokens ask for, adds one only to a
/// config without another mistake.
#[test]
fn another_mistake_is_named_before_a_missing_token() {
    for no_tokens in ["[server]\nlisten = \"0.0.0.0:8080\"", "[auth]"] {
        let error = |rest: &str| {
            let config =
                format!("{no_tokens}\n[[upstreams]]\nprovider_key = {{ env = \"K\" }}\n{rest}");
            Config::from_toml_str(&config).unwrap_err().to_string()
        };
        assert!(error("").contains("set provider to"), "{}", error(""));
        let tokens = error("provider = \"anthropic\"");
        assert!(tokens.contains("`wye token <name>`"), "{tokens}");
    }
}

#[test]
fn a_token_has_a_name_a_hash_and_maybe_limits() {
    let entry = |name: &str, sha256: &str, more: &str| {
        format!("[[auth.tokens]]\nname = \"{name}\"\nsha256 = \"{sha256}\"\n{more}\n")
    };
    let limits = "models = [\"claude-haiku-*\"]\nmax_output_tokens = 4000";
    // Capital digits are as good, and two may share a name.
    let auth = with_auth(&format!(
        "{TOKEN}\n{}{}",
        entry("alice", &"AB".repeat(32), ""),
        entry("support-bot", &"0f".repeat(32), limits)
    ))
    .unwrap();
    assert_eq!(auth.tokens[1].sha256.to_string(), "ab".repeat(32));
    let bot = &auth.tokens[2];
    assert_eq!(bot.name, "support-bot");
    assert!(bot.models.as_ref().unwrap()[0].matches("claude-haiku-4-5"));
    assert_eq!(bot.max_output_tokens, Some(4000));

    let error = |entries: &str| with_auth(entries).unwrap_err().to_string();
    let hash = "0f".repeat(32);
    // The token itself, by mistake: the message doesn't show it.
    let too_long = format!("{hash}0");
    for not_a_hash in [
        "wye_SECRET",
        "",
        &hash[1..],
        &too_long,
        &hash.replace('f', "g"),
        "é",
    ] {
        assert_eq!(
            error(&entry("alice", not_a_hash, "")),
            "auth: token \"alice\": sha256 must be 64 hexadecimal digits"
        );
    }
    // What `shasum` prints when the variable that it got was empty.
    let nothing = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    assert_eq!(
        error(&entry("alice", nothing, "")),
        "auth: token \"alice\": sha256 is the hash of nothing, not of a token"
    );
    assert_eq!(
        error(&entry(" ", &hash, "")),
        "auth: tokens[0]: name must not be empty"
    );
    assert_eq!(
        error(&(entry("alice", &hash, "") + &entry("bob", &hash.to_uppercase(), ""))),
        "auth: tokens: \"alice\" and \"bob\" are the same token"
    );
    assert_eq!(
        error(&entry("bot", &hash, "models = []")),
        "auth: token \"bot\": models must not be empty; omit it to allow every model"
    );
    assert_eq!(
        error(&entry("bot", &hash, "max_output_tokens = 0")),
        "auth.tokens.max_output_tokens must be greater than zero"
    );
}

/// It ends as the day begins, in UTC.
#[test]
fn a_token_may_end_on_a_day() {
    let expires = |value: &str| {
        with_auth(&format!("{TOKEN}expires = {value}")).map(|auth| auth.tokens[0].expires_at)
    };
    for day in ["2027-04-01", "\"2027-04-01\""] {
        assert_eq!(expires(day).unwrap(), Some(1_806_537_600), "{day}");
    }
    for not_a_day in [
        "2027-04-01T12:00:00Z",
        "2027-04-01T12:00:00",
        "12:00:00",
        "\"2027-02-29\"",
        "\"90d\"",
        "90",
        "true",
    ] {
        assert_eq!(
            expires(not_a_day).unwrap_err().to_string(),
            "auth: token \"alice\": expires must be a day, such as 2027-04-01",
            "{not_a_day}"
        );
    }
}

/// Callers have a gateway token, so the login or key of their own that an
/// entry would pass on isn't there. The gateway's key takes its place, under
/// the name that the provider's SDK knows.
#[test]
fn with_auth_the_keys_are_in_the_variables_that_the_sdks_read() {
    let with = |upstreams: &str| {
        Config::from_toml_str(&format!(
            "[server]\nlisten = \"0.0.0.0:8080\"\n{upstreams}\n\
             {TOKEN}"
        ))
    };
    let keys = |config: Config| -> Vec<String> {
        let upstreams = config.routes.upstreams();
        upstreams.map(|u| u.provider_key.to_string()).collect()
    };
    let openai = "[[upstreams]]\nprovider = \"openai\"";
    let both = format!("{openai}\n[[upstreams]]\nprovider = \"anthropic\"");
    assert_eq!(
        keys(with(&both).unwrap()),
        ["$ANTHROPIC_API_KEY", "$OPENAI_API_KEY"]
    );
    // Whose keys it has is for the config to say.
    let none = with("").unwrap_err().to_string();
    assert!(
        none.starts_with("with [auth], list each provider"),
        "{none}"
    );
    // Only at the provider's own address.
    let elsewhere = with(&format!(
        "{openai}\nbase_url = \"https://openrouter.ai/api/v1\""
    ));
    assert_eq!(
        elsewhere.unwrap_err().to_string(),
        "upstreams \"openai\": set provider_key to { env = \"NAME\" } or { file = \"path\" }"
    );
}

#[test]
fn auth_models_are_validated_patterns() {
    let with_models = |models: &str| with_auth(&format!("{models}\n{TOKEN}"));
    assert!(with_models("").unwrap().models.is_none());
    let models = with_models("models = [\"claude-haiku-*\", \"claude-sonnet-4-5\"]")
        .unwrap()
        .models
        .unwrap();
    assert!(models[0].matches("claude-haiku-4-5"));
    for bad in ["models = []", "models = [\"a*b\"]", "models = [\"\"]"] {
        assert!(
            matches!(with_models(bad), Err(ConfigError::Auth(_))),
            "{bad}"
        );
    }
    assert_eq!(
        with_models("max_output_tokens = 8000")
            .unwrap()
            .max_output_tokens,
        Some(8000)
    );
    assert_eq!(
        with_models("max_output_tokens = 0").unwrap_err(),
        ConfigError::Zero("auth.max_output_tokens")
    );
}

#[test]
fn identity_provider_issuers_are_validated() {
    let parse_auth = |auth: &str| {
        Config::from_toml_str(&format!(
            "[server]\nlisten = \"0.0.0.0:8080\"\n[[upstreams]]\nprovider = \"anthropic\"\nbase_url = \"https://api.anthropic.com\"\n\
             provider_key = {{ env = \"K\" }}\n[auth]\n{auth}"
        ))
    };
    let idp = "[[auth.identity_providers]]\nissuer = \"https://acme.okta.com\"\n\
               audience = \"wye-prod\"\nalgorithm = \"RS256\"\njwks_file = \"okta.jwks\"\n";
    // An identity provider alone is enough.
    let auth = parse_auth(idp).unwrap().auth.unwrap();
    assert!(auth.tokens.is_empty());
    let issuer = &auth.identity_providers[0];
    assert_eq!(issuer.algorithm, Algorithm::Rs256);
    assert_eq!(issuer.subject_claim, "sub");
    assert!(issuer.grants.is_empty());

    let grants = format!(
        "{idp}subject_claim = \"repository\"\n[[auth.identity_providers.grants]]\nclaim = \"repository_owner\"\n\
         value = \"acme\"\nmodels = [\"claude-haiku-*\"]\n"
    );
    // Where anyone can get a token, a grant says whose count.
    for issuer in [
        "https://token.actions.githubusercontent.com",
        "https://gitlab.com",
        "https://agent.buildkite.com",
        "https://accounts.google.com",
    ] {
        let shared = |auth: &str| parse_auth(&auth.replace("https://acme.okta.com", issuer));
        assert_eq!(
            shared(idp).unwrap_err().to_string(),
            format!(
                "auth: identity_providers[0]: anyone can get a token from {issuer}; \
                 say whose to accept in [[auth.identity_providers.grants]]"
            )
        );
        assert!(shared(&grants).is_ok(), "{issuer}");
    }
    let auth = parse_auth(&grants).unwrap().auth.unwrap();
    assert_eq!(auth.identity_providers[0].subject_claim, "repository");
    assert_eq!(
        auth.identity_providers[0].grants[0].models[0].to_string(),
        "claude-haiku-*"
    );

    let auth = parse_auth(&format!("{idp}{TOKEN}")).unwrap().auth.unwrap();
    assert!(auth.tokens.len() == 1 && auth.identity_providers.len() == 1);

    for bad in [
        idp.replace("RS256", "HS256"), // HMAC is never accepted
        idp.replace("RS256", "none"),
        idp.replace("okta.jwks", ""),
        format!("{idp}{idp}"), // duplicate issuer
        format!("{idp}subject_claim = \"\"\n"),
        format!(
            "{idp}[[auth.identity_providers.grants]]\nclaim = \"groups\"\nvalue = \"x\"\nmodels = []\n"
        ),
        format!(
            "{idp}[[auth.identity_providers.grants]]\nclaim = \"\"\nvalue = \"x\"\nmodels = [\"a\"]\n"
        ),
        format!(
            "{idp}[[auth.identity_providers.grants]]\nclaim = \"g\"\nvalue = \"x\"\nmodels = [\"a*b\"]\n"
        ),
        format!("{idp}jwks_url = \"https://example.com\"\n"), // the issuer says where
    ] {
        assert!(parse_auth(&bad).is_err(), "accepted:\n{bad}");
    }
}

/// Without a file, the issuer's own address is where its keys are.
#[test]
fn an_issuer_without_a_key_file_publishes_its_keys() {
    let provider = |issuer: &str, more: &str| {
        let config = format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nprovider_key = {{ env = \"K\" }}\n\
             [[auth.identity_providers]]\nissuer = \"{issuer}\"\naudience = \"wye\"\n{more}"
        );
        let config = Config::from_toml_str(&config).map_err(|e| e.to_string())?;
        Ok::<_, String>(config.auth.unwrap().identity_providers.remove(0))
    };
    for (issuer, document) in [
        (
            "https://acme.okta.com",
            "https://acme.okta.com/.well-known/openid-configuration",
        ),
        // Auth0's names end in a slash, and Entra ID's have a path.
        (
            "https://acme.auth0.com/",
            "https://acme.auth0.com/.well-known/openid-configuration",
        ),
        (
            "https://login.microsoftonline.com/acme/v2.0",
            "https://login.microsoftonline.com/acme/v2.0/.well-known/openid-configuration",
        ),
        (
            "http://127.0.0.1:8080/realms/acme",
            "http://127.0.0.1:8080/realms/acme/.well-known/openid-configuration",
        ),
    ] {
        let provider = provider(issuer, "").unwrap();
        assert_eq!(provider.issuer, issuer, "as the tokens say it");
        assert_eq!(
            provider.keys,
            KeySource::Published(document.parse().unwrap())
        );
        assert_eq!(provider.algorithm, Algorithm::Rs256, "nearly everyone's");
    }
    for (issuer, reason) in [
        ("acme.okta.com", "missing scheme"),
        (
            "http://acme.okta.com",
            "plain http is allowed only for loopback hosts",
        ),
        (
            "https://acme.okta.com?tenant=1",
            "query strings are not allowed",
        ),
    ] {
        assert_eq!(
            provider(issuer, "").unwrap_err(),
            format!(
                "auth: identity_providers[0]: Wye reads the keys at the issuer's address, and \
                 {issuer:?} isn't one ({reason}); write its https:// URL, or name a file with \
                 the keys in jwks_file"
            )
        );
        // With a file, it's only a name.
        let provider = provider(issuer, "jwks_file = \"idp.jwks\"\n").unwrap();
        assert_eq!(provider.keys, KeySource::File("idp.jwks".into()));
    }
}
