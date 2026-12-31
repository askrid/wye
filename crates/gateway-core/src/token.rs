//! Gateway tokens: who a caller is, and which models they may use.
//!
//! There are two kinds. A token of the config (`[[auth.tokens]]`) is a random
//! string, of which the gateway knows only the SHA-256. It is valid for as
//! long as its entry is there. A token of an identity provider is a JWT that
//! the provider has signed (`jwt`).
//!
//! Verification is pure: the caller passes the current time.

use std::{collections::HashMap, fmt, sync::Arc};

use ring::digest::{SHA256, digest};

use crate::{
    config::{Auth, IdentityProvider},
    policy::ModelPattern,
};

mod jwt;
mod keys;

use keys::VerifyKey;
pub use keys::{IssuerKeys, KeySetError};

/// How the tokens that `wye token` makes begin, so that a person or a secret
/// scanner can tell what they are.
pub const PREFIX: &str = "wye_";
/// Longer tokens are rejected before any decoding.
const MAX_TOKEN_BYTES: usize = 8 * 1024;

/// Who a verified token belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// The token's name in the config, or the identity provider's subject
    /// claim.
    pub subject: Box<str>,
    /// The `exp` claim, in Unix seconds: the token is valid strictly before
    /// it. `None` for a token of the config, which is valid until its entry
    /// goes.
    pub expires_at: Option<u64>,
    /// Models this token may use (its entry's, or an identity provider's
    /// matching grants); `None` leaves the configured list in charge. An empty
    /// list allows no model.
    pub models: Option<Box<[ModelPattern]>>,
    /// Largest output-token maximum this token may request.
    pub max_output_tokens: Option<u64>,
}

/// Why a gateway token was refused. Deliberately coarse in client responses;
/// the variants exist for logs and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenError {
    /// Longer than 8 KiB.
    TooLarge,
    /// Not in the config, and no identity provider's either.
    Unknown,
    /// Not three base64url parts of JSON in the shapes a JWT takes.
    Malformed,
    /// A header `alg` other than the provider's one algorithm.
    UnsupportedAlgorithm,
    /// No `kid`, or one that names no configured key.
    UnknownKey,
    /// The signature does not verify.
    BadSignature,
    /// `iss` is not the key's issuer.
    WrongIssuer,
    /// `aud` does not name the issuer's audience.
    WrongAudience,
    /// Past `exp`.
    Expired,
    /// `iat` or `nbf` is in the future, beyond the clock skew allowed.
    NotYetValid,
    /// The provider's subject claim is absent, empty, or not a string.
    MissingSubject,
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "token too large",
            Self::Unknown => "token is not in [[auth.tokens]]",
            Self::Malformed => "token is not well formed",
            Self::UnsupportedAlgorithm => "token algorithm is not the one its issuer uses",
            Self::UnknownKey => "token signed by an unknown key",
            Self::BadSignature => "token signature is invalid",
            Self::WrongIssuer => "token issuer is not accepted",
            Self::WrongAudience => "token audience does not match",
            Self::Expired => "token has expired",
            Self::NotYetValid => "token is not yet valid",
            Self::MissingSubject => "token lacks its subject claim",
        })
    }
}

impl std::error::Error for TokenError {}

/// The SHA-256 of a token, which is all the config has of it. That is safe
/// without a salt or a slow hash, because a token is random and too long to
/// guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TokenHash([u8; 32]);

/// The [`TokenHash`] of `token`.
pub fn hash(token: &str) -> TokenHash {
    let hash = digest(&SHA256, token.as_bytes());
    TokenHash(hash.as_ref().try_into().unwrap_or_default())
}

impl TokenHash {
    /// The hash that 64 hexadecimal digits stand for.
    pub(crate) fn parse(hex: &str) -> Option<Self> {
        let mut hash = [0; 32];
        for (i, digit) in hex.chars().enumerate() {
            let byte = hash.get_mut(i / 2)?;
            *byte = *byte << 4 | u8::try_from(digit.to_digit(16)?).ok()?;
        }
        (hex.len() == 64).then_some(Self(hash))
    }
}

impl fmt::Display for TokenHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

/// `bytes` in hexadecimal, two lowercase digits for each.
pub fn hex(bytes: &[u8]) -> String {
    let digit = |four_bits: u8| char::from_digit(four_bits.into(), 16).unwrap_or_default();
    bytes
        .iter()
        .flat_map(|byte| [digit(byte >> 4), digit(byte & 15)])
        .collect()
}

/// Checks tokens against those of the config and the identity providers' keys.
pub struct Verifier {
    /// Whose the config's tokens are, by their hash.
    tokens: HashMap<TokenHash, Arc<Identity>>,
    /// Every key by its id, with the index of its provider.
    keys: HashMap<Box<str>, (VerifyKey, usize)>,
    providers: Vec<IdentityProvider>,
}

impl fmt::Debug for Verifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Verifier")
            .field("tokens", &self.tokens.len())
            .field("keys", &self.keys.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Verifier {
    /// `issuer_keys` holds each `auth.identity_providers` entry's parsed key
    /// set, in order; an issuer without one accepts no token. A key id used
    /// twice, in any two sets, is an error: a token's `kid` must name one key.
    pub fn new(auth: &Auth, issuer_keys: Vec<IssuerKeys>) -> Result<Self, KeySetError> {
        let mut keys = HashMap::new();
        for (provider, set) in issuer_keys.into_iter().enumerate() {
            for (kid, key) in set.keys {
                if keys.contains_key(&kid) {
                    return Err(KeySetError::DuplicateKid(kid.into()));
                }
                keys.insert(kid, (key, provider));
            }
        }
        Ok(Self {
            tokens: auth
                .tokens
                .iter()
                .map(|token| (token.sha256, Arc::new(token.identity())))
                .collect(),
            keys,
            providers: auth.identity_providers.clone(),
        })
    }

    /// Verifies `token` at Unix time `now`, in seconds.
    pub fn verify(&self, token: &str, now: u64) -> Result<Arc<Identity>, TokenError> {
        if token.len() > MAX_TOKEN_BYTES {
            return Err(TokenError::TooLarge);
        }
        if let Some(identity) = self.tokens.get(&hash(token)) {
            return Ok(Arc::clone(identity));
        }
        if self.providers.is_empty() || token.starts_with(PREFIX) {
            return Err(TokenError::Unknown);
        }
        self.verify_jwt(token, now).map(Arc::new)
    }
}

#[cfg(test)]
mod tests;
