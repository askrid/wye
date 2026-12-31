//! How a request names its model at each upstream.

use crate::config::Upstream;

/// The part of a body that names a model, `prefix` and `name` together. They
/// have no escapes, wherever they come from.
pub fn in_body(prefix: &str, name: &str) -> String {
    ["\"model\":\"", prefix, name, "\""].concat()
}

impl Upstream {
    /// What the body has here in the place of its `"model": "…"` if `model`
    /// is to run; `None` if that stays. `aliased` says that the body has an
    /// alias there.
    pub fn naming(&self, model: &str, aliased: bool) -> Option<String> {
        let prefix = self.model_prefix.as_ref();
        let prefix = prefix.and_then(|prefix| prefix.needed_by(model));
        (aliased || prefix.is_some()).then(|| in_body(prefix.unwrap_or_default(), model))
    }
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    #[test]
    fn a_body_changes_only_for_an_alias_or_a_prefix() {
        let config = Config::from_toml_str(
            "[[upstreams]]\nprovider = \"anthropic\"\nprovider_key = { env = \"A\" }\n\
             [[upstreams]]\nprovider = \"bedrock\"\nbase_url = \"https://b.example\"\n\
             provider_key = { env = \"B\" }\n",
        )
        .unwrap();
        let model = "claude-opus-5-6";
        let short = Some(r#""model":"claude-opus-5-6""#.to_owned());
        let long = Some(r#""model":"anthropic.claude-opus-5-6""#.to_owned());
        let named: Vec<_> = config
            .routes
            .upstreams()
            .map(|upstream| [false, true].map(|aliased| upstream.naming(model, aliased)))
            .collect();
        assert_eq!(named, [[None, short], [long.clone(), long]]);
    }
}
