//! The gateway token of a request: where it is, and whose.

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use gateway_core::token::{Identity, TokenError, Verifier};
use http::{HeaderMap, header::AUTHORIZATION};

use crate::X_API_KEY;

/// Checks the token in the request's `headers` ([`token_from`]).
pub(crate) fn authenticate(
    verifier: &Verifier,
    headers: &HeaderMap,
) -> Result<Arc<Identity>, TokenError> {
    let token = token_from(headers).ok_or(TokenError::Malformed)?;
    // A clock before 1970 makes every token look expired: fail closed.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(u64::MAX, |d| d.as_secs());
    verifier.verify(token, now)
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
