//! `[auth]`: Wye's own signing keys and the identity providers.

use super::*;

/// Issuers that everyone with an account there shares, and where the caller
/// picks the audience (their docs, read on 2026-12-31): GitHub Actions,
/// GitLab.com, Buildkite and Google. A gateway that trusts one without a grant
/// is open to all of them.
const SHARED_ISSUERS: [&str; 4] = [
    "https://token.actions.githubusercontent.com",
    "https://gitlab.com",
    "https://agent.buildkite.com",
    "https://accounts.google.com",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawAuth {
    audience: Option<String>,
    max_gateway_token_ttl: Option<String>,
    /// Ed25519 public keys, unpadded base64url.
    #[serde(default)]
    signing_keys: Vec<String>,
    #[serde(default)]
    identity_providers: Vec<RawIdentityProvider>,
    models: Option<Vec<String>>,
    max_output_tokens: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIdentityProvider {
    issuer: String,
    audience: String,
    algorithm: String,
    jwks_file: PathBuf,
    subject_claim: Option<String>,
    #[serde(default)]
    grants: Vec<RawGrant>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGrant {
    claim: String,
    value: String,
    models: Vec<String>,
}

pub(super) fn validate_auth(raw: RawAuth) -> Result<Auth, ConfigError> {
    let err = |msg: String| ConfigError::Auth(msg);
    let own = match (raw.audience, raw.signing_keys.is_empty()) {
        (None, true) => None,
        (Some(audience), false) => Some(validate_own(audience, raw.signing_keys)?),
        (Some(_), true) => {
            return Err(err("audience needs at least one key in signing_keys".into()));
        }
        (None, false) => {
            return Err(err(
                "signing_keys needs an audience; omit both to trust only \
                 [[auth.identity_providers]]"
                    .into(),
            ));
        }
    };
    if own.is_none() && raw.identity_providers.is_empty() {
        return Err(err(
            "set audience and signing_keys, or at least one [[auth.identity_providers]]".into(),
        ));
    }
    let mut identity_providers: Vec<IdentityProvider> =
        Vec::with_capacity(raw.identity_providers.len());
    for (i, raw_idp) in raw.identity_providers.into_iter().enumerate() {
        let idp = validate_identity_provider(raw_idp, i)?;
        let taken = (own.is_some() && idp.issuer == OWN_ISSUER)
            || identity_providers
                .iter()
                .any(|other| other.issuer == idp.issuer);
        if taken {
            return Err(err(format!("duplicate issuer {:?}", idp.issuer)));
        }
        identity_providers.push(idp);
    }
    let models = match raw.models {
        Some(list) if list.is_empty() => {
            return Err(err(
                "models must not be empty; omit it to allow every model".into(),
            ));
        }
        Some(list) => Some(patterns(&list, "models").map_err(err)?),
        None => None,
    };
    Ok(Auth {
        own,
        identity_providers,
        models,
        max_output_tokens: raw
            .max_output_tokens
            .map(|n| nonzero(n, "auth.max_output_tokens"))
            .transpose()?,
        max_gateway_token_ttl: running(
            raw.max_gateway_token_ttl,
            DEFAULT_MAX_GATEWAY_TOKEN_TTL,
            MAX_GATEWAY_TOKEN_TTL,
            "auth.max_gateway_token_ttl",
        )?,
    })
}

fn validate_own(audience: String, raw_keys: Vec<String>) -> Result<OwnIssuer, ConfigError> {
    let err = |msg: String| ConfigError::Auth(msg);
    if audience.is_empty() {
        return Err(err("audience must not be empty".into()));
    }
    let mut keys: Vec<PublicKey> = Vec::with_capacity(raw_keys.len());
    for (i, encoded) in raw_keys.iter().enumerate() {
        let Some(key) = PublicKey::decode(encoded) else {
            return Err(err(format!(
                "signing_keys[{i}] is not an Ed25519 public key, 32 bytes in unpadded base64url"
            )));
        };
        if crate::token::anyone_can_sign(&key.ed25519_public_key) {
            return Err(err(format!(
                "signing_keys[{i}] is no real key, anyone can sign for it; `wye token keygen` \
                 makes one"
            )));
        }
        if keys
            .iter()
            .any(|k| k.ed25519_public_key == key.ed25519_public_key)
        {
            return Err(err(format!("signing_keys[{i}] is listed twice")));
        }
        keys.push(key);
    }
    Ok(OwnIssuer { audience, keys })
}

fn validate_identity_provider(
    raw: RawIdentityProvider,
    index: usize,
) -> Result<IdentityProvider, ConfigError> {
    let err = |msg: String| ConfigError::Auth(format!("identity_providers[{index}]: {msg}"));
    if raw.issuer.is_empty() || raw.audience.is_empty() {
        return Err(err("issuer and audience must not be empty".into()));
    }
    let Some(algorithm) = Algorithm::parse(&raw.algorithm) else {
        return Err(err(format!(
            "algorithm {:?} is not RS256, ES256, or EdDSA",
            raw.algorithm
        )));
    };
    if raw.jwks_file.as_os_str().is_empty() {
        return Err(err("jwks_file must not be empty".into()));
    }
    let subject_claim = raw.subject_claim.unwrap_or_else(|| "sub".to_owned());
    if subject_claim.is_empty() {
        return Err(err("subject_claim must not be empty".into()));
    }
    let mut grants = Vec::with_capacity(raw.grants.len());
    for grant in raw.grants {
        if grant.claim.is_empty() || grant.value.is_empty() {
            return Err(err("grants need a non-empty claim and value".into()));
        }
        if grant.models.is_empty() {
            return Err(err(format!(
                "grant {}={:?}: models must not be empty",
                grant.claim, grant.value
            )));
        }
        grants.push(Grant {
            models: patterns(&grant.models, "grants.models").map_err(err)?,
            claim: grant.claim,
            value: grant.value,
        });
    }
    if grants.is_empty() && SHARED_ISSUERS.contains(&&*raw.issuer) {
        return Err(err(format!(
            "anyone can get a token from {}; say whose to accept in \
             [[auth.identity_providers.grants]]",
            raw.issuer
        )));
    }
    Ok(IdentityProvider {
        issuer: raw.issuer,
        audience: raw.audience,
        algorithm,
        jwks_file: raw.jwks_file,
        subject_claim,
        grants,
    })
}

fn patterns(list: &[String], field: &str) -> Result<Vec<ModelPattern>, String> {
    list.iter()
        .map(|p| {
            ModelPattern::parse(p).ok_or_else(|| {
                format!("{field}: {p:?} is not a model name or a prefix ending in *")
            })
        })
        .collect()
}
