//! The access token that a machine in Google Cloud has for its own account.

use http::{Request, StatusCode};
use serde::Deserialize;

use crate::fetch::{self, Fetcher};

/// Where virtual machines, pods on GKE and Cloud Run services get it. Only
/// machines there know the name.
const TOKEN: &str = "http://metadata.google.internal/computeMetadata/v1/instance/\
                     service-accounts/default/token";

/// How many characters of the server's own words an error repeats.
const MOST_SAID: usize = 500;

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
    let answer = fetch::block_on(async { Fetcher::new(&[], None)?.fetch(request).await })?;
    let answer = answer.map_err(|why| {
        format!(
            "not set, and Google's metadata server can't be reached ({why}). Only machines in \
             Google Cloud have that server. Elsewhere, set \
             provider_key = {{ command = \"gcloud auth print-access-token\" }}"
        )
    })?;
    if answer.status() != StatusCode::OK {
        let said = String::from_utf8_lossy(answer.body());
        let said: String = said.trim().chars().take(MOST_SAID).collect();
        let status = answer.status().as_u16();
        return Err(format!(
            "Google's metadata server answered {status}: {said}"
        ));
    }
    // The parser's own error could repeat a part of the token.
    serde_json::from_slice(answer.body())
        .map(|Answer { access_token }| access_token)
        .map_err(|_| "Google's metadata server answered without an access_token".to_owned())
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    use super::*;

    /// What comes of an answer with `status` and `body`, and the request that
    /// got it.
    fn asked(status: &str, body: &str) -> (Result<String, String>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/token", listener.local_addr().unwrap());
        let length = body.len();
        let answer = format!("HTTP/1.1 {status}\r\ncontent-length: {length}\r\n\r\n{body}");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = [0; 1024];
            let read = stream.read(&mut head).unwrap();
            stream.write_all(answer.as_bytes()).unwrap();
            String::from_utf8_lossy(&head[..read]).to_lowercase()
        });
        (token_at(&address), server.join().unwrap())
    }

    #[test]
    fn the_metadata_server_gives_the_token_to_who_asks_as_google_wants() {
        let (token, request) = asked(
            "200 OK",
            r#"{"access_token":"ya29.SECRET","expires_in":3599,"token_type":"Bearer"}"#,
        );
        assert_eq!(token, Ok("ya29.SECRET".to_owned()));
        assert!(request.starts_with("get /token http/1.1\r\n"), "{request}");
        assert!(
            request.contains("\r\nmetadata-flavor: google\r\n"),
            "{request}"
        );
    }

    #[test]
    fn an_error_says_what_the_server_said_and_never_a_token() {
        let long = "x".repeat(MOST_SAID + 1);
        let start = "Google's metadata server answered";
        for (status, body, why) in [
            (
                "403 Forbidden",
                "Unable to generate access token; IAM returned 403\n",
                "403: Unable to generate access token; IAM returned 403",
            ),
            ("404 Not Found", &long, &format!("404: {}", &long[1..])),
            (
                "200 OK",
                r#"{"access_token":["ya29.SECRET"]}"#,
                "without an access_token",
            ),
        ] {
            assert_eq!(asked(status, body).0, Err(format!("{start} {why}")));
        }
        // Nothing listens there, as outside Google Cloud.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
        let why = token_at(&format!("http://{}/token", closed.unwrap())).unwrap_err();
        for part in ["(nothing listens there)", "gcloud auth print-access-token"] {
            assert!(why.contains(part), "{why}");
        }
    }
}
