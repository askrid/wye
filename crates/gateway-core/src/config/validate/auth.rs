//! `[auth]`: tokens and identity providers.

use super::*;
use crate::{
    date::midnight,
    token::{self, TokenHash},
};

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
    #[serde(default)]
    tokens: Vec<RawToken>,
    #[serde(default)]
    identity_providers: Vec<RawIdentityProvider>,
    models: Option<Vec<String>>,
    max_output_tokens: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawToken {
    name: String,
    sha256: String,
    expires: Option<toml::Value>,
    models: Option<Vec<String>>,
    max_output_tokens: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIdentityProvider {
    issuer: String,
    audience: String,
    algorithm: Option<String>,
    jwks_file: Option<PathBuf>,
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
    if raw.tokens.is_empty() && raw.identity_providers.is_empty() {
        return Err(err(
            "nobody could use the gateway; make a token with `wye token <name>`, or add an \
             identity provider as [[auth.identity_providers]]"
                .into(),
        ));
    }
    let mut tokens: Vec<Token> = Vec::with_capacity(raw.tokens.len());
    for (i, raw_token) in raw.tokens.into_iter().enumerate() {
        let token = validate_token(raw_token, i)?;
        if let Some(same) = tokens.iter().find(|t| t.sha256 == token.sha256) {
            return Err(err(format!(
                "tokens: {:?} and {:?} are the same token",
                same.name, token.name
            )));
        }
        tokens.push(token);
    }
    let mut identity_providers: Vec<IdentityProvider> =
        Vec::with_capacity(raw.identity_providers.len());
    for (i, raw_idp) in raw.identity_providers.into_iter().enumerate() {
        let idp = validate_identity_provider(raw_idp, i)?;
        if identity_providers
            .iter()
            .any(|other| other.issuer == idp.issuer)
        {
            return Err(err(format!("duplicate issuer {:?}", idp.issuer)));
        }
        identity_providers.push(idp);
    }
    Ok(Auth {
        tokens,
        identity_providers,
        models: models(raw.models).map_err(err)?,
        max_output_tokens: raw
            .max_output_tokens
            .map(|n| nonzero(n, "auth.max_output_tokens"))
            .transpose()?,
    })
}

fn validate_token(raw: RawToken, index: usize) -> Result<Token, ConfigError> {
    if raw.name.trim().is_empty() {
        return Err(ConfigError::Auth(format!(
            "tokens[{index}]: name must not be empty"
        )));
    }
    let err = |msg: String| ConfigError::Auth(format!("token {:?}: {msg}", raw.name));
    // The value stays out of the message: it could be the token itself.
    let Some(sha256) = TokenHash::parse(&raw.sha256) else {
        return Err(err("sha256 must be 64 hexadecimal digits".into()));
    };
    if sha256 == token::hash("") {
        return Err(err("sha256 is the hash of nothing, not of a token".into()));
    }
    // With quotes or without: there is nothing else that it could mean.
    let day = |value: toml::Value| match value {
        toml::Value::Datetime(day) => midnight(&day.to_string()),
        toml::Value::String(day) => midnight(&day),
        _ => None,
    };
    Ok(Token {
        sha256,
        expires_at: raw
            .expires
            .map(|value| {
                day(value).ok_or_else(|| err("expires must be a day, such as 2027-04-01".into()))
            })
            .transpose()?,
        models: models(raw.models).map_err(err)?,
        max_output_tokens: raw
            .max_output_tokens
            .map(|n| nonzero(n, "auth.tokens.max_output_tokens"))
            .transpose()?,
        name: raw.name,
    })
}

fn validate_identity_provider(
    raw: RawIdentityProvider,
    index: usize,
) -> Result<IdentityProvider, ConfigError> {
    let err = |msg: String| ConfigError::Auth(format!("identity_providers[{index}]: {msg}"));
    if raw.issuer.is_empty() || raw.audience.is_empty() {
        return Err(err("issuer and audience must not be empty".into()));
    }
    let algorithm = match raw.algorithm {
        Some(name) => Algorithm::parse(&name)
            .ok_or_else(|| err(format!("algorithm {name:?} is not RS256, ES256, or EdDSA")))?,
        None => Algorithm::Rs256,
    };
    let keys = match raw.jwks_file {
        Some(file) if file.as_os_str().is_empty() => {
            return Err(err("jwks_file must not be empty".into()));
        }
        Some(file) => KeySource::File(file),
        None => {
            let document = document_of(&raw.issuer).map_err(|reason| {
                err(format!(
                    "Wye reads the keys at the issuer's address, and {:?} isn't one ({reason}); \
                     write its https:// URL, or name a file with the keys in jwks_file",
                    raw.issuer
                ))
            })?;
            KeySource::Published(document)
        }
    };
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
        keys,
        subject_claim,
        grants,
    })
}

/// The address of the document in which `issuer` says where its keys are
/// (OpenID Connect Discovery 1.0, section 4.1).
fn document_of(issuer: &str) -> Result<Uri, &'static str> {
    let (scheme, authority, path) = split_url(issuer)?;
    Uri::builder()
        .scheme(scheme)
        .authority(authority)
        .path_and_query(format!("{path}/.well-known/openid-configuration"))
        .build()
        .map_err(|_| "not a valid URL")
}

/// A `models` list, of `[auth]` or of a token. An empty one is a mistake: it
/// would allow no model.
fn models(list: Option<Vec<String>>) -> Result<Option<Vec<ModelPattern>>, String> {
    match list {
        Some(list) if list.is_empty() => {
            Err("models must not be empty; omit it to allow every model".into())
        }
        Some(list) => patterns(&list, "models").map(Some),
        None => Ok(None),
    }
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
