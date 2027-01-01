//! How a request names its model at each upstream.
//!
//! Nearly every provider reads it from the body, some under a longer name.
//! Google's Vertex AI has Anthropic's Messages API with two differences: the
//! address names the model and says whether to stream, and the body has the
//! version of the API instead.

use std::{fmt::Write, sync::Arc};

use http::HeaderValue;

use crate::{
    api::Kind,
    config::{Provider, Upstream},
};

/// What the paths of Vertex AI's models begin with, after the project and the
/// location.
const VERTEX_MODELS: &str = "/publishers/anthropic/models";
/// Where Vertex AI counts tokens, as if that were a model.
pub const VERTEX_COUNT: &str = "/publishers/anthropic/models/count-tokens:rawPredict";

/// What a request says about its model.
#[derive(Debug, Clone)]
pub struct Wanted {
    /// The model that runs, an alias already resolved.
    pub model: Arc<str>,
    /// Whether the body has an alias for it.
    pub aliased: bool,
    /// What Wye knows about the endpoint.
    pub kind: Kind,
    /// Whether the body asks for a stream, read only where an upstream needs
    /// it ([`Route::reads_stream`](crate::route::Route::reads_stream)).
    pub streamed: bool,
    /// Its `anthropic-version`.
    pub version: Option<HeaderValue>,
}

/// How a request says so to one upstream.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Naming {
    /// What the body has in the place of its `"model": "…"`; `None` if that
    /// stays.
    pub in_body: Option<String>,
    /// What follows the upstream's own address, in the place of the
    /// endpoint's path and the query; `None` if they stay.
    pub path: Option<String>,
}

/// The part of a body that names a model, `prefix` and `name` together. They
/// have no escapes, wherever they come from.
pub fn in_body(prefix: &str, name: &str) -> String {
    ["\"model\":\"", prefix, name, "\""].concat()
}

impl Upstream {
    /// How a request that wants `wanted` names its model here.
    pub fn naming(&self, wanted: &Wanted) -> Naming {
        let prefix = self.model_prefix.as_ref();
        let prefix = prefix.and_then(|prefix| prefix.needed_by(&wanted.model));
        let long = prefix.is_some();
        let prefix = prefix.unwrap_or_default();
        if self.provider == Provider::Vertex {
            return at_vertex(wanted, &dated([prefix, &wanted.model].concat()));
        }
        Naming {
            in_body: (wanted.aliased || long).then(|| in_body(prefix, &wanted.model)),
            path: None,
        }
    }
}

/// How a request that wants `wanted` names it at Vertex AI, where it's
/// `name`.
fn at_vertex(wanted: &Wanted, name: &str) -> Naming {
    let version = version(wanted.version.as_ref());
    let version = ["\"anthropic_version\":\"", version, "\""].concat();
    let (in_body, path) = if wanted.kind == Kind::Free {
        let named = in_body("", name);
        ([&*version, ",", &named].concat(), VERTEX_COUNT.to_owned())
    } else {
        let method = if wanted.streamed {
            ":streamRawPredict"
        } else {
            ":rawPredict"
        };
        // The caller chose the name, but not the rest of the address.
        let path = [VERTEX_MODELS, "/", &escaped(name), method].concat();
        (version, path)
    };
    Naming {
        in_body: Some(in_body),
        path: Some(path),
    }
}

/// `name` as Vertex AI writes it: with an `@` before the date that ends the
/// names of older models, `claude-haiku-4-5@20251001`.
fn dated(name: String) -> String {
    match name.rsplit_once('-') {
        Some((model, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => {
            [model, "@", date].concat()
        }
        _ => name,
    }
}

/// The `anthropic_version` for a request with `header`. Vertex AI has a name
/// of its own for the version that most clients still send. In a later one,
/// answers look different, so that goes on as it is.
fn version(header: Option<&HeaderValue>) -> &str {
    const COMMON: &str = "2023-06-01";
    let is_date = |v: &&str| {
        let shape = v.bytes().zip(COMMON.bytes());
        v.len() == COMMON.len()
            && shape.into_iter().all(|(b, common)| match common {
                b'-' => b == b'-',
                _ => b.is_ascii_digit(),
            })
    };
    header
        .and_then(|v| v.to_str().ok())
        // It becomes a part of the body, so nothing but a date will do.
        .filter(is_date)
        .filter(|&date| date > COMMON)
        .unwrap_or("vertex-2023-10-16")
}

/// `text` as one part of an address, where it changes nothing else. All but
/// letters, digits and `-._~@` are written like `%2F`, which is a slash.
pub fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for &b in text.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'@') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const VERTEX: &str = "provider = \"vertex\"\n\
        base_url = \"https://aiplatform.googleapis.com/v1/projects/p/locations/global\"";
    const COMMON: &str = r#""anthropic_version":"vertex-2023-10-16""#;

    /// What the only upstream of a config, `entry`, makes of `wanted`: the
    /// body's part and the path.
    fn naming(entry: &str, wanted: &Wanted) -> (Option<String>, Option<String>) {
        let config = Config::from_toml_str(&format!(
            "[[upstreams]]\n{entry}\nprovider_key = {{ env = \"K\" }}\n"
        ))
        .unwrap();
        let naming = config.routes.upstreams().next().unwrap().naming(wanted);
        (naming.in_body, naming.path)
    }

    fn wanted(model: &str) -> Wanted {
        Wanted {
            model: model.into(),
            aliased: false,
            kind: Kind::Limited,
            streamed: false,
            version: None,
        }
    }

    #[test]
    fn a_body_changes_only_for_an_alias_or_a_prefix() {
        let anthropic = "provider = \"anthropic\"";
        let bedrock = "provider = \"bedrock\"\nbase_url = \"https://b.example\"";
        let (short, long) = (
            r#""model":"claude-opus-5-6""#,
            r#""model":"anthropic.claude-opus-5-6""#,
        );
        for (entry, aliased, expected) in [
            (anthropic, false, None),
            (anthropic, true, Some(short)),
            (bedrock, false, Some(long)),
            (bedrock, true, Some(long)),
        ] {
            let wanted = Wanted {
                aliased,
                ..wanted("claude-opus-5-6")
            };
            let expected = (expected.map(str::to_owned), None);
            assert_eq!(naming(entry, &wanted), expected, "{entry}, {aliased}");
        }
    }

    #[test]
    fn vertex_has_the_model_in_the_address_and_the_version_in_the_body() {
        let model = |method: &str| format!("/publishers/anthropic/models/{method}");
        let plain = wanted("claude-opus-5-6");
        let streamed = Wanted {
            streamed: true,
            aliased: true,
            ..plain.clone()
        };
        // Counting tokens is a model there, and the body names the real one.
        let counted = Wanted {
            kind: Kind::Free,
            ..wanted("claude-haiku-4-5-20251001")
        };
        for (wanted, body, path) in [
            (plain, COMMON.to_owned(), "claude-opus-5-6:rawPredict"),
            (
                streamed,
                COMMON.to_owned(),
                "claude-opus-5-6:streamRawPredict",
            ),
            (
                counted,
                format!(r#"{COMMON},"model":"claude-haiku-4-5@20251001""#),
                "count-tokens:rawPredict",
            ),
        ] {
            assert_eq!(naming(VERTEX, &wanted), (Some(body), Some(model(path))));
        }
        // A prefix goes in front there too.
        let own = format!("{VERTEX}\nmodel_prefix = \"team-\"");
        let (_, path) = naming(&own, &wanted("claude-opus-4-1-20250805"));
        assert_eq!(
            path.unwrap(),
            model("team-claude-opus-4-1@20250805:rawPredict")
        );
    }

    #[test]
    fn only_a_date_at_the_end_is_written_with_an_at_sign() {
        for (name, there) in [
            ("claude-opus-4-1-20250805", "claude-opus-4-1@20250805"),
            ("claude-opus-4-1@20250805", "claude-opus-4-1@20250805"),
            ("claude-opus-5-6", "claude-opus-5-6"),
            ("claude-opus-4-1-2025080", "claude-opus-4-1-2025080"),
            ("claude-opus-4-1-2025080x", "claude-opus-4-1-2025080x"),
            ("claude-20250805-next", "claude-20250805-next"),
            ("20250805", "20250805"),
            ("", ""),
        ] {
            assert_eq!(dated(name.to_owned()), there);
        }
    }

    /// Clients of the common version would misread the answers of a later one,
    /// and the other way round.
    #[test]
    fn a_later_version_goes_on_as_it_is() {
        let common = "vertex-2023-10-16";
        for (sent, expected) in [
            ("2023-06-01", common),
            ("2023-01-01", common),
            ("2026-10-21", "2026-10-21"),
            ("latest", common),
            ("", common),
            ("9999-99-99\"", common),
            ("9999-9\",\"9", common),
            ("9999/99/99", common),
        ] {
            let header = HeaderValue::from_str(sent).unwrap();
            assert_eq!(version(Some(&header)), expected, "{sent}");
        }
        assert_eq!(version(None), common);
    }

    #[test]
    fn a_name_stays_one_segment_of_the_address() {
        for (name, there) in [
            ("claude-opus-4@20250514", "claude-opus-4@20250514"),
            ("../../x", "..%2F..%2Fx"),
            ("x:predict?a=b#c", "x%3Apredict%3Fa%3Db%23c"),
            ("a%2Fb;c d", "a%252Fb%3Bc%20d"),
            ("é\n", "%C3%A9%0A"),
        ] {
            assert_eq!(escaped(name), there);
        }
    }
}
