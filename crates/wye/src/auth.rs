//! Gateway token checks, with the last accepted token kept per connection.
//!
//! Clients such as Claude Code keep a connection open and send the same token
//! with every request. For a token of an identity provider the check is a
//! signature, about 88 µs of CPU for Ed25519, so each connection remembers the
//! last token it accepted, and a request with the same bytes only has its
//! expiry checked again. The answer is the one that a full check would give,
//! because the config and the key sets are fixed while the process runs.
//!
//! Nothing is shared between connections. A connection holds one token, and
//! only one that was accepted, so the size limit for tokens bounds it.

use std::{
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use gateway_core::token::{Identity, TokenError, Verifier};
use http::{HeaderMap, header::AUTHORIZATION};

use crate::X_API_KEY;

/// The last token accepted on one connection.
#[derive(Default)]
pub(crate) struct ConnectionAuth {
    /// Uncontended: an HTTP/1.1 connection handles one request at a time.
    /// Held only to compare or replace, never during verification or `.await`.
    last: Mutex<Option<Verified>>,
}

struct Verified {
    token: Box<[u8]>,
    /// Shared with each request it authenticates, so a cache hit allocates nothing.
    identity: Arc<Identity>,
}

/// Checks the token in the request's `headers` ([`token_from`]).
pub(crate) fn authenticate(
    verifier: &Verifier,
    headers: &HeaderMap,
    connection: &ConnectionAuth,
) -> Result<Arc<Identity>, TokenError> {
    let token = token_from(headers).ok_or(TokenError::Malformed)?;
    // A clock before 1970 makes every token look expired: fail closed.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(u64::MAX, |d| d.as_secs());
    authenticate_at(verifier, token, now, connection)
}

/// The token in `Authorization: Bearer` (Claude Code's
/// `ANTHROPIC_AUTH_TOKEN`) or else `x-api-key` (`ANTHROPIC_API_KEY`).
pub(crate) fn token_from(headers: &HeaderMap) -> Option<&str> {
    let bearer = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim());
    bearer.or_else(|| headers.get(X_API_KEY).and_then(|v| v.to_str().ok()))
}

fn authenticate_at(
    verifier: &Verifier,
    token: &str,
    now: u64,
    connection: &ConnectionAuth,
) -> Result<Arc<Identity>, TokenError> {
    // A poisoned lock only means another request on this connection panicked;
    // the cached value is still a fully verified token.
    let mut last = connection
        .last
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(verified) = last.as_ref()
        && constant_time_eq(&verified.token, token.as_bytes())
    {
        if verified.identity.expired(now) {
            *last = None;
            return Err(TokenError::Expired);
        }
        return Ok(Arc::clone(&verified.identity));
    }
    drop(last);

    let identity = Arc::new(verifier.verify(token, now)?);
    *connection
        .last
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Verified {
        token: token.as_bytes().into(),
        identity: Arc::clone(&identity),
    });
    Ok(identity)
}

/// Compares without an early exit, so timing does not reveal how much of a
/// presented token matches the cached one.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && std::hint::black_box(a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y))) == 0
}

#[cfg(test)]
mod tests {
    use gateway_core::{
        config::{Auth, Token},
        token,
    };

    use super::*;

    const NOW: u64 = 1_800_000_000;

    /// A verifier for this one token, whose name is `name`.
    fn verifier(name: &str, token: &str) -> Verifier {
        let token = Token {
            name: name.into(),
            sha256: token::hash(token),
            models: None,
            max_output_tokens: None,
        };
        let auth = Auth {
            tokens: vec![token],
            identity_providers: Vec::new(),
            models: None,
            max_output_tokens: None,
        };
        Verifier::new(&auth, Vec::new()).unwrap()
    }

    #[test]
    fn a_token_is_checked_once_per_connection() {
        let connection = ConnectionAuth::default();
        let alice = verifier("alice", "wye_a");
        authenticate_at(&alice, "wye_a", NOW, &connection).unwrap();
        // This verifier would refuse the token; the connection remembers it.
        let bob = verifier("bob", "wye_b");
        let identity = authenticate_at(&bob, "wye_a", NOW, &connection).unwrap();
        assert_eq!(&*identity.subject, "alice");
        // Any other token is checked, and replaces the first once accepted.
        for refused in ["wye_c", "wye_", "wye_ab", ""] {
            let result = authenticate_at(&bob, refused, NOW, &connection);
            assert_eq!(result, Err(TokenError::Unknown), "{refused:?}");
            assert!(authenticate_at(&bob, "wye_a", NOW, &connection).is_ok());
        }
        authenticate_at(&bob, "wye_b", NOW, &connection).unwrap();
        assert!(authenticate_at(&bob, "wye_a", NOW, &connection).is_err());
    }

    #[test]
    fn a_remembered_token_still_expires() {
        let verifier = verifier("alice", "wye_a");
        let mut identity = verifier.verify("wye_a", NOW).unwrap();
        identity.expires_at = Some(NOW + 60);
        let connection = ConnectionAuth {
            last: Mutex::new(Some(Verified {
                token: b"from an identity provider".as_slice().into(),
                identity: Arc::new(identity),
            })),
        };
        let check = |now| authenticate_at(&verifier, "from an identity provider", now, &connection);
        assert!(check(NOW + 59).is_ok());
        assert_eq!(check(NOW + 60), Err(TokenError::Expired));
        // It's forgotten, so the next check is a full one.
        assert_eq!(check(NOW), Err(TokenError::Unknown));
    }

    #[test]
    fn constant_time_eq_matches_slice_equality() {
        for (a, b) in [
            ("", ""),
            ("a", "a"),
            ("a", "b"),
            ("ab", "a"),
            ("abc", "abd"),
        ] {
            assert_eq!(
                constant_time_eq(a.as_bytes(), b.as_bytes()),
                a == b,
                "{a:?} {b:?}"
            );
        }
    }
}
