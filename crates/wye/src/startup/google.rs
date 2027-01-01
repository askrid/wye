//! The access token that a machine in Google Cloud has for its own account.

use http::Request;
use serde::Deserialize;

use crate::fetch::{self, Fetcher};

/// Where virtual machines, pods on GKE and Cloud Run services get it. Only
/// machines there know the name.
const TOKEN: &str = "http://metadata.google.internal/computeMetadata/v1/instance/\
                     service-accounts/default/token";

/// What the server answers, as far as Wye reads it.
#[derive(Deserialize)]
struct Answer {
    access_token: String,
}

/// The token, or why there is none.
pub(super) fn token() -> Result<String, String> {
    token_at(TOKEN)
}

fn token_at(address: &str) -> Result<String, String> {
    let request = Request::get(address).header("metadata-flavor", "Google");
    // A proxy can't go there: the server answers only the machine itself.
    let answer = fetch::block_on(async { Fetcher::new(&[], None)?.read(request).await })?;
    let answer = answer.map_err(|why| {
        format!(
            "not set, and no token came from Google: {why}. Outside Google Cloud, set \
             provider_key to {{ command = \"gcloud auth print-access-token\" }}"
        )
    })?;
    // The parser's own error could repeat a part of the token.
    serde_json::from_slice(&answer)
        .map(|Answer { access_token }| access_token)
        .map_err(|_| format!("{address} answered without an access_token"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What comes of an answer with `status` and `body`, which only a request
    /// as Google wants it gets.
    fn asked(status: u16, body: &str) -> (Result<String, String>, String) {
        let body = body.to_owned();
        let address = wye_testkit::serve(move |request| {
            let request = request.to_lowercase();
            assert!(request.starts_with("get /token http/1.1\r\n"), "{request}");
            assert!(
                request.contains("\r\nmetadata-flavor: google\r\n"),
                "{request}"
            );
            (status, body.clone())
        }) + "/token";
        (token_at(&address), address)
    }

    #[test]
    fn the_metadata_server_gives_the_token_to_who_asks_as_google_wants() {
        let (token, _) = asked(
            200,
            r#"{"access_token":"ya29.SECRET","expires_in":3599,"token_type":"Bearer"}"#,
        );
        assert_eq!(token, Ok("ya29.SECRET".to_owned()));
    }

    #[test]
    fn an_error_says_what_the_server_said_and_never_a_token() {
        let long = "x".repeat(501);
        for (status, body, why) in [
            (
                403,
                "Unable to generate access token; IAM returned 403\n",
                " answered 403: Unable to generate access token; IAM returned 403. Outside",
            ),
            (
                404,
                &*long,
                &*format!(" answered 404: {}. Outside", &long[1..]),
            ),
            (404, "<html>", " answered 404. Outside"),
            (
                200,
                r#"{"access_token":["ya29.SECRET"]}"#,
                " answered without an access_token",
            ),
        ] {
            let (token, address) = asked(status, body);
            let error = token.unwrap_err();
            assert!(error.contains(&format!("{address}{why}")), "{error}");
            assert!(!error.contains("ya29"), "{error}");
        }
        // Nothing listens there, as outside Google Cloud.
        let why = token_at("http://127.0.0.1:9/token").unwrap_err();
        for part in [
            "127.0.0.1:9/token: nothing listens there",
            "gcloud auth print-access-token",
        ] {
            assert!(why.contains(part), "{why}");
        }
    }
}
