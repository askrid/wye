//! The document in which an identity provider says where its keys are (OpenID
//! Connect Discovery 1.0, section 4).

use std::fmt;

use http::{Uri, uri::Scheme};
use serde::Deserialize;

use crate::config::is_loopback_host;

/// Why such a document can't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryError {
    /// Not JSON with an `issuer` and a `jwks_uri`.
    Json(String),
    /// About another issuer than the one it was read from, by its name.
    OtherIssuer(String),
    /// Its `jwks_uri` isn't an https URL.
    KeysAddress(String),
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(e) => write!(f, "not an identity provider's document: {e}"),
            Self::OtherIssuer(issuer) => {
                write!(
                    f,
                    "the issuer calls itself {issuer:?} there, so write it that way"
                )
            }
            Self::KeysAddress(url) => write!(f, "its jwks_uri {url:?} is not an https URL"),
        }
    }
}

impl std::error::Error for DiscoveryError {}

#[derive(Deserialize)]
struct Document {
    issuer: String,
    jwks_uri: String,
}

/// Where the keys of `issuer` are, by the document read from its address. They
/// can be on another host, as Google's are, and as with every address, plain
/// http is only for a loopback one.
pub fn keys_address(document: &[u8], issuer: &str) -> Result<Uri, DiscoveryError> {
    let document: Document =
        serde_json::from_slice(document).map_err(|e| DiscoveryError::Json(e.to_string()))?;
    // Its tokens have the same name as `iss`, so none would be accepted.
    if document.issuer != issuer {
        return Err(DiscoveryError::OtherIssuer(document.issuer));
    }
    let safe = |uri: &Uri| match uri.scheme() {
        Some(scheme) if *scheme == Scheme::HTTPS => true,
        Some(scheme) => *scheme == Scheme::HTTP && uri.host().is_some_and(is_loopback_host),
        None => false,
    };
    match document.jwks_uri.parse() {
        Ok(uri) if safe(&uri) => Ok(uri),
        _ => Err(DiscoveryError::KeysAddress(document.jwks_uri)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISSUER: &str = "https://accounts.google.com";

    #[test]
    fn an_issuer_says_where_its_keys_are() {
        for keys in [
            "https://www.googleapis.com/oauth2/v3/certs",
            // Entra ID's, for an app with keys of its own.
            "https://login.microsoftonline.com/acme/discovery/keys?appid=6731de76",
            "http://127.0.0.1:8080/keys",
        ] {
            let document = format!(
                r#"{{"issuer":"{ISSUER}","jwks_uri":"{keys}","response_types_supported":["code"]}}"#
            );
            let address = keys_address(document.as_bytes(), ISSUER).unwrap();
            assert_eq!(address.to_string(), keys);
        }
    }

    #[test]
    fn a_document_that_leads_nowhere_safe_is_refused() {
        let why = |document: &str| {
            keys_address(document.as_bytes(), ISSUER)
                .unwrap_err()
                .to_string()
        };
        assert_eq!(
            why(r#"{"issuer":"https://accounts.google.com/","jwks_uri":"https://a/keys"}"#),
            "the issuer calls itself \"https://accounts.google.com/\" there, so write it that way"
        );
        for keys in [
            "http://www.googleapis.com/certs",
            "ftp://a/keys",
            "/certs",
            "",
        ] {
            assert_eq!(
                why(&format!(r#"{{"issuer":"{ISSUER}","jwks_uri":"{keys}"}}"#)),
                format!("its jwks_uri {keys:?} is not an https URL")
            );
        }
        for document in [
            "<html>",
            "[]",
            r#"{"issuer":"https://accounts.google.com"}"#,
        ] {
            let why = why(document);
            assert!(
                why.starts_with("not an identity provider's document: "),
                "{why}"
            );
        }
    }
}
