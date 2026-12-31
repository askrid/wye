//! Reads the identity providers' keys, from a file or from where a provider
//! publishes them.

use std::{path::Path, sync::Arc, time::Duration};

use bytes::Bytes;
use gateway_core::{
    config::{Algorithm, IdentityProvider, KeySource},
    token::{IssuerKeys, keys_address},
};
use http::{Request, StatusCode, Uri};

use super::{Renewable, StartupError, file_error};
use crate::{
    fetch::{self, Fetcher},
    proxy::Proxy,
};

/// How often published keys are read again, as Envoy does it too. Those who
/// sign with a new key at once lose at most this long.
const EVERY: Duration = Duration::from_secs(5 * 60);

/// How many characters an error has about them. It quotes the provider, whose
/// answers can be long.
const MOST_SAID: usize = 500;

/// The keys of `provider`. Those in a file (relative to `config_dir`) stay as
/// they are, and a changed file makes another gateway. Published ones are
/// read again now and then, through `proxy` where it leads.
pub(crate) fn issuer_keys(
    provider: &IdentityProvider,
    config_dir: &Path,
    proxy: Option<&Arc<Proxy>>,
) -> Result<Renewable<IssuerKeys>, StartupError> {
    let algorithm = provider.algorithm;
    match &provider.keys {
        KeySource::File(path) => keys_in(path, config_dir, algorithm).map(Into::into),
        KeySource::Published(document) => {
            let (issuer, document) = (provider.issuer.clone(), document.clone());
            let proxy = proxy.cloned();
            Renewable::read(Some(EVERY), move || {
                published(&issuer, &document, algorithm, proxy.clone()).map_err(|reason| {
                    StartupError::IssuerKeys {
                        issuer: issuer.clone(),
                        reason: reason.chars().take(MOST_SAID).collect(),
                    }
                })
            })
        }
    }
}

/// The keys for `algorithm` in the file `path`, relative to `config_dir`.
pub(crate) fn keys_in(
    path: &Path,
    config_dir: &Path,
    algorithm: Algorithm,
) -> Result<IssuerKeys, StartupError> {
    let path = config_dir.join(path);
    let error = file_error("auth.identity_providers.jwks_file", &path);
    let jwks = std::fs::read(&path).map_err(|e| error(e.to_string()))?;
    IssuerKeys::parse(&jwks, algorithm).map_err(|e| error(e.to_string()))
}

/// The keys for `algorithm` that `issuer` publishes where its `document`
/// says; else why they can't be read.
fn published(
    issuer: &str,
    document: &Uri,
    algorithm: Algorithm,
    proxy: Option<Arc<Proxy>>,
) -> Result<IssuerKeys, String> {
    fetch::block_on(async {
        let fetcher = Fetcher::new(&[], proxy)?;
        let read = async |uri: &Uri| -> Result<Bytes, String> {
            let answer = fetcher.fetch(Request::get(uri.clone())).await;
            let answer = answer.map_err(|why| format!("{uri}: {why}"))?;
            match answer.status() {
                StatusCode::OK => Ok(answer.into_body()),
                status => Err(format!("{uri} answered {}", status.as_u16())),
            }
        };
        let keys = keys_address(&read(document).await?, issuer);
        let keys = keys.map_err(|e| format!("{document}: {e}"))?;
        IssuerKeys::parse(&read(&keys).await?, algorithm).map_err(|e| format!("{keys}: {e}"))
    })?
}

#[cfg(test)]
mod tests {
    use gateway_core::config::Config;
    use wye_testkit::jwt::{IdpKey, Publisher, jwks};

    use super::*;

    /// The provider whose tokens name `issuer`, with more `lines`.
    fn provider(issuer: &str, lines: &str) -> IdentityProvider {
        let config = Config::from_toml_str(&format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nprovider_key = {{ env = \"UNUSED\" }}\n\
             [[auth.identity_providers]]\nissuer = \"{issuer}\"\naudience = \"wye\"\n{lines}"
        ));
        config.unwrap().auth.unwrap().identity_providers.remove(0)
    }

    fn read(provider: &IdentityProvider) -> Result<String, String> {
        issuer_keys(provider, Path::new(""), None)
            .map(|keys| format!("{:?}", keys.get()))
            .map_err(|e| e.to_string())
    }

    #[test]
    fn a_provider_says_where_it_publishes_its_keys() {
        let (rsa, ec) = (IdpKey::rs256(), IdpKey::es256());
        let publisher = Publisher::of(jwks(&[(&rsa, "rsa-1"), (&ec, "ec-1")]));
        let issuer = &publisher.issuer;
        assert_eq!(read(&provider(issuer, "")), Ok(r#"["rsa-1"]"#.to_owned()));
        assert_eq!(
            read(&provider(issuer, "algorithm = \"ES256\"\n")),
            Ok(r#"["ec-1"]"#.to_owned())
        );
    }

    #[test]
    fn an_error_says_where_the_way_to_the_keys_ends() {
        let publisher = Publisher::of(jwks(&[(&IdpKey::es256(), "ec-1")]));
        let issuer = publisher.issuer.clone();
        let document = format!("{issuer}/.well-known/openid-configuration");
        let why = |issuer: &str| {
            let why = read(&provider(issuer, "")).unwrap_err();
            let start = format!("auth: can't read the keys of {issuer}: ");
            why.strip_prefix(&start).expect(&why).to_owned()
        };
        assert_eq!(
            why(&issuer),
            format!("{issuer}/keys: no RS256 signing key in the set")
        );
        publisher.publish(None);
        assert_eq!(why(&issuer), format!("{issuer}/keys answered 503"));
        publisher.describe("{}");
        assert_eq!(
            why(&issuer),
            format!(
                "{document}: not an identity provider's document: missing field `issuer` at \
                 line 1 column 2"
            )
        );
        let elsewhere = format!("{issuer}/acme");
        assert_eq!(
            why(&elsewhere),
            format!("{elsewhere}/.well-known/openid-configuration answered 404")
        );
        // Nothing listens on that port.
        assert_eq!(
            why("http://127.0.0.1:9"),
            "http://127.0.0.1:9/.well-known/openid-configuration: nothing listens there"
        );
    }

    /// An error goes to the log, and says no more than anyone would read.
    #[test]
    fn neither_an_answer_nor_an_error_is_endless() {
        let publisher = Publisher::of(" ".repeat(1024 * 1024 + 1));
        let issuer = &publisher.issuer;
        let why = || read(&provider(issuer, "")).unwrap_err();
        assert_eq!(
            why(),
            format!(
                "auth: can't read the keys of {issuer}: {issuer}/keys: the answer is over 1 MiB"
            )
        );
        let name = "a".repeat(10_000);
        publisher.describe(&format!(r#"{{"issuer":"{name}","jwks_uri":""}}"#));
        let why = why();
        assert!(
            why.contains("calls itself \"aaaa") && why.len() < 600,
            "{why}"
        );
    }
}
