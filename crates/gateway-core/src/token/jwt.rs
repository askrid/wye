//! Identity providers' tokens: compact JWTs (RS256, ES256, or EdDSA).
//!
//! A token's `kid` selects its key, and the key belongs to one provider, whose
//! one algorithm the header must name: the algorithm is fixed by
//! configuration, never chosen by the token, so `alg: none` and
//! algorithm-confusion attacks have nothing to select. Claims are parsed only
//! after the signature verifies, and then must name that key's issuer.
//!
//! Providers add header fields of their own (`typ`, `x5t`), which are ignored,
//! except `crit`, which is rejected (RFC 7515 §4.1.11). They also name claims
//! freely, so those are read as a JSON object.

use std::borrow::Cow;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Map, Value};

use super::{Identity, TokenError, Verifier};
use crate::{
    config::{Grant, IdentityProvider},
    policy::ModelPattern,
};

/// Tolerated clock skew for `iat` and `nbf`. Expiry is strict.
const CLOCK_SKEW_SECS: u64 = 60;

/// A token's header. Its strings are borrowed unless they hold an escape, such
/// as PHP's `\/` for a slash.
#[derive(Deserialize)]
struct Header<'a> {
    #[serde(borrow)]
    alg: Cow<'a, str>,
    /// Empty when there is none.
    #[serde(borrow, default)]
    kid: Cow<'a, str>,
    crit: Option<IgnoredAny>,
}

impl Verifier {
    pub(super) fn verify_jwt(&self, token: &str, now: u64) -> Result<Identity, TokenError> {
        let mut parts = token.split('.');
        let (Some(header_b64), Some(claims_b64), Some(signature_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(TokenError::Malformed);
        };
        let header_json = decode(header_b64)?;
        let header: Header<'_> =
            serde_json::from_slice(&header_json).map_err(|_| TokenError::Malformed)?;
        let (key, provider) = self.keys.get(&*header.kid).ok_or(TokenError::UnknownKey)?;
        let provider = self
            .providers
            .get(*provider)
            .ok_or(TokenError::UnknownKey)?;
        if header.crit.is_some() {
            return Err(TokenError::Malformed);
        }
        if header.alg != provider.algorithm.as_str() {
            return Err(TokenError::UnsupportedAlgorithm);
        }
        // The signature covers the encoded header and claims exactly as sent.
        let signed_len = header_b64.len() + 1 + claims_b64.len();
        let signed = token.get(..signed_len).ok_or(TokenError::Malformed)?;
        if !key.verify(signed.as_bytes(), &decode(signature_b64)?) {
            return Err(TokenError::BadSignature);
        }
        // Claims are parsed only after the signature holds.
        let claims: Map<String, Value> =
            serde_json::from_slice(&decode(claims_b64)?).map_err(|_| TokenError::Malformed)?;
        let expires_at = check(provider, &claims, now)?;
        Ok(Identity {
            expires_at: Some(expires_at),
            ..provider.identity(&claims)?
        })
    }
}

/// Checks the claims that every token has at Unix time `now`; gives `exp`.
fn check(
    provider: &IdentityProvider,
    claims: &Map<String, Value>,
    now: u64,
) -> Result<u64, TokenError> {
    let number = |name: &str| match claims.get(name) {
        None => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or(TokenError::Malformed),
    };
    let exp = number("exp")?.ok_or(TokenError::Malformed)?;
    let iat = number("iat")?.ok_or(TokenError::Malformed)?;
    let earliest = number("nbf")?.unwrap_or(iat).max(iat);
    if claims.get("iss").and_then(Value::as_str) != Some(&provider.issuer) {
        return Err(TokenError::WrongIssuer);
    }
    if !has(claims, "aud", &provider.audience) {
        return Err(TokenError::WrongAudience);
    }
    if now >= exp {
        return Err(TokenError::Expired);
    }
    if earliest > now.saturating_add(CLOCK_SKEW_SECS) {
        return Err(TokenError::NotYetValid);
    }
    Ok(exp)
}

impl IdentityProvider {
    /// Who a token with these claims belongs to, and the models it is granted.
    /// Whether the token is valid is for the caller to know: `wye check` asks
    /// this for the claims in a policy test.
    pub fn identity(&self, claims: &Map<String, Value>) -> Result<Identity, TokenError> {
        let subject = claims
            .get(&self.subject_claim)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(TokenError::MissingSubject)?;
        Ok(Identity {
            subject: subject.into(),
            expires_at: None,
            models: granted(&self.grants, claims),
            max_output_tokens: None,
        })
    }
}

/// The models a token is granted: `None` without grants, otherwise the union
/// of the matching grants (empty if none match).
fn granted(grants: &[Grant], claims: &Map<String, Value>) -> Option<Box<[ModelPattern]>> {
    if grants.is_empty() {
        return None;
    }
    let matching = grants.iter().filter(|g| has(claims, &g.claim, &g.value));
    Some(matching.flat_map(|g| g.models.iter().cloned()).collect())
}

/// Whether the claim `name` is `value`, or a list with `value` in it.
fn has(claims: &Map<String, Value>, name: &str, value: &str) -> bool {
    match claims.get(name) {
        Some(Value::String(one)) => one == value,
        Some(Value::Array(list)) => list.iter().any(|v| v.as_str() == Some(value)),
        _ => false,
    }
}

fn decode(part: &str) -> Result<Vec<u8>, TokenError> {
    B64.decode(part).map_err(|_| TokenError::Malformed)
}
