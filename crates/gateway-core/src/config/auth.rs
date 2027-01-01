//! `[auth]`: the tokens and the identity providers a gateway accepts.

use super::*;
use crate::token::{Identity, TokenHash};

/// Who may use the gateway (see [`crate::token`]): those with a token of the
/// config, those with one of an identity provider, or both.
#[derive(Debug, Clone)]
pub struct Auth {
    /// The tokens that `wye token` made, by their hashes.
    pub tokens: Vec<Token>,
    /// Identity providers whose tokens are accepted directly.
    pub identity_providers: Vec<IdentityProvider>,
    /// Models any token may use; `None` allows every model. A token's own
    /// models, or an issuer's grants, narrow this, never widen it.
    pub models: Option<Vec<ModelPattern>>,
    /// Largest output-token maximum any request may ask for; a token's own can
    /// only lower it.
    pub max_output_tokens: Option<u64>,
}

/// A token of the config (`[[auth.tokens]]`): a random string that only its
/// owner has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// Whose it is, in usage records and aliases. Several may share a name,
    /// such as an old and a new one while they are exchanged.
    pub name: String,
    /// What the config has in place of the token itself.
    pub sha256: TokenHash,
    /// When it ends, in Unix seconds: as the day begins that its entry names.
    /// `None` if it ends only with the entry.
    pub expires_at: Option<u64>,
    /// Models it may use; `None` leaves [`Auth::models`] in charge.
    pub models: Option<Vec<ModelPattern>>,
    /// Largest output-token maximum it may ask for.
    pub max_output_tokens: Option<u64>,
}

impl Token {
    /// Who a caller with this token is.
    pub fn identity(&self) -> Identity {
        Identity {
            subject: self.name.as_str().into(),
            expires_at: self.expires_at,
            models: self.models.as_deref().map(Into::into),
            max_output_tokens: self.max_output_tokens,
        }
    }
}

/// An identity provider (`[[auth.identity_providers]]`) whose JWTs Wye verifies
/// directly.
#[derive(Debug, Clone)]
pub struct IdentityProvider {
    /// Required `iss` claim.
    pub issuer: String,
    /// Required `aud` claim (one of them, if a list).
    pub audience: String,
    /// The one algorithm accepted from this issuer, never read from the token
    /// (default RS256).
    pub algorithm: Algorithm,
    /// Where its public keys are.
    pub keys: KeySource,
    /// The claim that names the token's subject (default `sub`).
    pub subject_claim: String,
    /// Models granted by claim values. Empty: `[auth] models` applies
    /// alone. Otherwise a token gets the union of its matching
    /// grants, and one matching none may use no model.
    pub grants: Vec<Grant>,
}

/// Where an identity provider's JSON Web Key Set is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySource {
    /// In a file, relative to the config file.
    File(PathBuf),
    /// Where the document at this address says
    /// ([`token::keys_address`](crate::token::keys_address)), which is the
    /// issuer's own.
    Published(Uri),
}

/// Signature algorithms accepted from identity providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    /// RSASSA-PKCS1-v1_5 with SHA-256, keys of 2048 to 8192 bits.
    Rs256,
    /// ECDSA on P-256 with SHA-256.
    Es256,
    /// Ed25519.
    EdDsa,
}

impl Algorithm {
    pub(crate) const ALL: [Self; 3] = [Self::Rs256, Self::Es256, Self::EdDsa];

    /// The JOSE `alg` name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rs256 => "RS256",
            Self::Es256 => "ES256",
            Self::EdDsa => "EdDSA",
        }
    }

    /// The algorithm a JOSE `alg` names, if accepted.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == name)
    }
}

/// Models a token gets when its `claim` equals `value`, or is a list
/// containing it (for example `groups`).
#[derive(Debug, Clone)]
pub struct Grant {
    /// The token claim read.
    pub claim: String,
    /// The value that grants the models.
    pub value: String,
    /// The models granted.
    pub models: Vec<ModelPattern>,
}
