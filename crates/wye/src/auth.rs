//! The gateway token of a request: where it is, and whose.

use std::{
    sync::{Arc, PoisonError, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

use gateway_core::{
    config::{Auth, IdentityProvider, KeySource},
    token::{Identity, IssuerKeys, TokenError, Verifier},
};
use http::{HeaderMap, header::AUTHORIZATION};

use crate::{X_API_KEY, message, startup::Renewable};

/// A [`Verifier`] that gets the keys which identity providers publish while
/// the gateway runs.
#[derive(Debug)]
pub struct LiveVerifier {
    auth: Auth,
    /// Each identity provider's keys, in the config's order. The gateway that
    /// a changed config makes takes them over.
    keys: Vec<Arc<Renewable<IssuerKeys>>>,
    /// Made of them. Each request takes this lock, only to copy the pointer.
    current: RwLock<Arc<Verifier>>,
}

impl LiveVerifier {
    /// `keys` are those of each identity provider in `auth`, in order.
    pub(crate) fn new(auth: &Auth, keys: Vec<Arc<Renewable<IssuerKeys>>>) -> Self {
        Self {
            current: RwLock::new(verifier(auth, &keys)),
            auth: auth.clone(),
            keys,
        }
    }

    /// The verifier for the next request.
    pub fn current(&self) -> Arc<Verifier> {
        let current = self.current.read();
        Arc::clone(&current.unwrap_or_else(PoisonError::into_inner))
    }

    /// The keys that `provider` publishes, if they are here.
    pub(crate) fn published_by(
        &self,
        provider: &IdentityProvider,
    ) -> Option<Arc<Renewable<IssuerKeys>>> {
        let known = |other: &IdentityProvider| {
            matches!(provider.keys, KeySource::Published(_))
                && (&other.keys, other.algorithm) == (&provider.keys, provider.algorithm)
        };
        let mut all = self.auth.identity_providers.iter().zip(&self.keys);
        let (_, keys) = all.find(|(other, _)| known(other))?;
        Some(Arc::clone(keys))
    }

    /// Reads the published keys again that are old by `now`, and waits for
    /// them. If a provider's can't be read, its old ones stay in use.
    pub(crate) fn renew(&self, now: SystemTime) {
        let mut renewed = false;
        for (provider, keys) in self.auth.identity_providers.iter().zip(&self.keys) {
            let Some(tried) = keys.renew(now) else {
                continue;
            };
            renewed |= tried.outcome.is_ok();
            match tried.outcome {
                Err(why) if tried.news => {
                    message(format_args!("the old keys stay in use: {why}"));
                }
                Ok(()) if tried.news => message(format_args!(
                    "auth: the keys of {} can be read again",
                    provider.issuer
                )),
                _ => {}
            }
        }
        if renewed {
            let new = verifier(&self.auth, &self.keys);
            *self.current.write().unwrap_or_else(PoisonError::into_inner) = new;
        }
    }
}

fn verifier(auth: &Auth, keys: &[Arc<Renewable<IssuerKeys>>]) -> Arc<Verifier> {
    let keys = keys.iter().map(|keys| keys.get());
    Arc::new(Verifier::new(auth, keys))
}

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

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use gateway_core::config::Config;
    use wye_testkit::jwt::{IdpKey, Publisher, jwks};

    use super::*;

    /// The verifier for tokens of each of `providers`.
    fn live(providers: &[&Publisher]) -> LiveVerifier {
        let provider = |publisher: &&Publisher| {
            format!(
                "[[auth.identity_providers]]\nissuer = \"{}\"\naudience = \"wye\"\n",
                publisher.issuer
            )
        };
        let providers: String = providers.iter().map(provider).collect();
        let config = Config::from_toml_str(&format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nprovider_key = {{ env = \"UNUSED\" }}\n\
             {providers}"
        ));
        let verifier = crate::verifier(&config.unwrap(), Path::new(""), None, None);
        verifier.unwrap().unwrap()
    }

    /// Whether it accepts a token that `publisher` signs with `key` as `kid`.
    fn accepts(live: &LiveVerifier, publisher: &Publisher, key: &IdpKey, kid: &str) -> bool {
        let claims = format!(
            r#"{{"iss":"{}","aud":"wye","sub":"alice","iat":1000,"exp":2000}}"#,
            publisher.issuer
        );
        let verified = live.current().verify(&key.token(kid, &claims), 1500);
        verified.is_ok()
    }

    const EVERY: Duration = Duration::from_secs(5 * 60);

    #[test]
    fn a_new_key_counts_once_it_is_read() {
        let (one, two) = (IdpKey::rs256(), IdpKey::rs256_other());
        let publisher = Publisher::of(jwks(&[(&one, "one")]));
        let live = live(&[&publisher]);
        let start = SystemTime::now();
        assert!(accepts(&live, &publisher, &one, "one"));

        publisher.publish(Some(jwks(&[(&two, "two")])));
        live.renew(start + EVERY - Duration::from_secs(10));
        assert_eq!(publisher.reads(), 1, "not five minutes yet");
        assert!(!accepts(&live, &publisher, &two, "two"));
        live.renew(start + EVERY);
        assert!(accepts(&live, &publisher, &two, "two"));
        assert!(!accepts(&live, &publisher, &one, "one"), "no longer there");
    }

    /// A provider that doesn't answer keeps its keys, and doesn't keep others
    /// from getting new ones.
    #[test]
    fn providers_do_not_wait_for_each_other() {
        let (one, two) = (IdpKey::rs256(), IdpKey::rs256_other());
        let down = Publisher::of(jwks(&[(&one, "down-1")]));
        let up = Publisher::of(jwks(&[(&one, "up-1")]));
        let live = live(&[&down, &up]);
        let start = SystemTime::now();
        down.publish(None);
        up.publish(Some(jwks(&[(&two, "up-2")])));
        live.renew(start + EVERY);
        assert!(accepts(&live, &down, &one, "down-1"));
        assert!(accepts(&live, &up, &two, "up-2"));

        // It's asked again after a minute, and the other one isn't.
        down.publish(Some(jwks(&[(&two, "down-2")])));
        live.renew(start + EVERY + Duration::from_secs(60));
        assert!(accepts(&live, &down, &two, "down-2"));
        assert_eq!((down.reads(), up.reads()), (3, 2));
    }
}
