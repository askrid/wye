//! `GET /v1/models`: the configured model catalog, filtered by the caller's
//! model permissions.
//!
//! The answer has the fields of both APIs' lists, so Claude Code's model
//! picker, the SDKs, and OpenAI-compatible agents all read it.
//!
//! Each entry is serialized once, when the gateway is made, and entries the
//! configured ceiling excludes are dropped then, so a request only narrows by
//! the gateway token's models (its entry's, or an identity provider's grants)
//! and concatenates bytes. Aliases follow the models; each is listed when the
//! model it resolves to for the caller is permitted, since `when` rules
//! make that per subject.

use bytes::{BufMut, Bytes, BytesMut};
use gateway_core::{
    alias::{Alias, Aliases},
    config::{DiscoveredModel, Discovery},
    policy::{self, ModelPattern},
};

struct Entry {
    /// The model checked against permissions; for an alias, resolved per caller.
    id: Box<str>,
    alias: Option<Alias>,
    /// The entry's JSON object.
    json: Box<[u8]>,
    /// The id as a JSON string, for `first_id` and `last_id`.
    id_json: Box<[u8]>,
}

impl Entry {
    /// The entry of `model`, whose permission is checked as `alias` when
    /// its id is one.
    fn new(model: &DiscoveredModel, alias: Option<Alias>) -> Self {
        let id = &*model.id;
        let mut object = serde_json::json!({
            "id": id,
            // Anthropic's list. A release date that isn't known is the epoch.
            "type": "model",
            "display_name": model.display_name.as_deref().unwrap_or(id),
            "created_at": "1970-01-01T00:00:00Z",
            // OpenAI's.
            "object": "model",
            "created": 0,
            "owned_by": "wye",
        });
        if let (Some(object), Some(text)) = (object.as_object_mut(), &model.description) {
            object.insert("description".into(), text.as_str().into());
        }
        Self {
            id: id.into(),
            alias,
            json: object.to_string().into_bytes().into(),
            id_json: serde_json::Value::from(id).to_string().into_bytes().into(),
        }
    }
}

/// The catalog after the configured ceiling, ready to serve.
pub(crate) struct ModelCatalog {
    entries: Vec<Entry>,
    /// Applied per request to aliases, whose model depends on the caller.
    ceiling: Option<Box<[ModelPattern]>>,
}

impl ModelCatalog {
    /// The `[discovery]` models and `aliases` within the configured
    /// `ceiling` of model permissions.
    pub(crate) fn new(
        discovery: &Discovery,
        aliases: Option<&Aliases>,
        ceiling: Option<&[ModelPattern]>,
    ) -> Self {
        // A request for an alias's name gets the alias's model, so an id that
        // is also an alias is checked like the alias, per caller.
        let alias_named = |id: &str| aliases.and_then(|a| a.get(id)).cloned();
        let mut entries: Vec<Entry> = discovery
            .models
            .iter()
            .filter(|m| alias_named(&m.id).is_some() || policy::permitted(ceiling, None, &m.id))
            .map(|m| Entry::new(m, alias_named(&m.id)))
            .collect();
        let listed = |name: &str| discovery.models.iter().any(|m| m.id == name);
        entries.extend(
            aliases
                .into_iter()
                .flat_map(Aliases::iter)
                .filter(|a| !listed(a.name()))
                .map(|alias| {
                    let model = DiscoveredModel {
                        id: alias.name().to_string(),
                        display_name: None,
                        description: None,
                    };
                    Entry::new(&model, Some(alias.clone()))
                }),
        );
        Self {
            entries,
            ceiling: ceiling.map(Into::into),
        }
    }

    /// The list response for a caller whose credential grants `granted`
    /// (`None`: no narrowing) and names `subject`. One page: `has_more` is
    /// always false.
    pub(crate) fn list(&self, granted: Option<&[ModelPattern]>, subject: Option<&str>) -> Bytes {
        let mut visible = self
            .entries
            .iter()
            .filter(|e| match &e.alias {
                None => policy::permitted(None, granted, &e.id),
                Some(alias) => {
                    policy::permitted(self.ceiling.as_deref(), granted, alias.model_for(subject))
                }
            })
            .peekable();
        let mut buf = BytesMut::with_capacity(256);
        buf.put_slice(br#"{"object":"list","data":["#);
        let first = visible.peek().map(|e| &*e.id_json);
        let mut last = None;
        for (i, entry) in visible.enumerate() {
            if i > 0 {
                buf.put_u8(b',');
            }
            buf.put_slice(&entry.json);
            last = Some(&*entry.id_json);
        }
        buf.put_slice(br#"],"has_more":false,"first_id":"#);
        buf.put_slice(first.unwrap_or(b"null"));
        buf.put_slice(br#","last_id":"#);
        buf.put_slice(last.unwrap_or(b"null"));
        buf.put_u8(b'}');
        buf.freeze()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn discovery(ids: &[&str]) -> Discovery {
        Discovery {
            models: ids
                .iter()
                .map(|id| DiscoveredModel {
                    id: (*id).into(),
                    display_name: (*id == "claude-sonnet-4-6").then(|| "Sonnet \"4.6\"".into()),
                    description: None,
                })
                .collect(),
        }
    }

    fn patterns(list: &[&str]) -> Vec<ModelPattern> {
        list.iter()
            .map(|p| ModelPattern::parse(p).unwrap())
            .collect()
    }

    fn parse(bytes: Bytes) -> serde_json::Value {
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn lists_what_both_ceiling_and_credential_allow() {
        let ceiling = patterns(&["claude-*"]);
        let catalog = ModelCatalog::new(
            &discovery(&["claude-sonnet-4-6", "gpt-5", "claude-haiku-4-5"]),
            None,
            Some(&ceiling),
        );

        let all = parse(catalog.list(None, None));
        let ids: Vec<_> = all["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["claude-sonnet-4-6", "claude-haiku-4-5"]);
        // Each entry has what Anthropic's SDKs require of one, and OpenAI's.
        assert_eq!(
            all["data"][0],
            serde_json::json!({
                "id": "claude-sonnet-4-6",
                "type": "model",
                "display_name": "Sonnet \"4.6\"",
                "created_at": "1970-01-01T00:00:00Z",
                "object": "model",
                "created": 0,
                "owned_by": "wye",
            })
        );
        assert_eq!(all["data"][1]["display_name"], "claude-haiku-4-5");
        assert_eq!(all["object"], "list");
        assert_eq!(all["has_more"], false);
        assert_eq!(all["first_id"], "claude-sonnet-4-6");
        assert_eq!(all["last_id"], "claude-haiku-4-5");

        let haiku = parse(catalog.list(Some(&patterns(&["claude-haiku-*"])), None));
        assert_eq!(haiku["data"].as_array().unwrap().len(), 1);
        assert_eq!(haiku["first_id"], "claude-haiku-4-5");

        let none = parse(catalog.list(Some(&patterns(&["claude-opus-*"])), None));
        assert_eq!(none["data"].as_array().unwrap().len(), 0);
        assert!(none["first_id"].is_null() && none["last_id"].is_null());
    }

    #[test]
    fn aliases_are_listed_when_their_model_for_the_caller_is_permitted() {
        let ceiling = patterns(&["claude-haiku-*", "claude-sonnet-*"]);
        let rollout = (vec!["canary".to_string()], "claude-haiku-5-5".to_string());
        let aliases = Aliases::new(vec![
            Alias::new("coding", "claude-opus-5-5", [rollout]).unwrap(),
            Alias::new("fast", "claude-sonnet-5-5", []).unwrap(),
        ])
        .unwrap();
        let catalog = ModelCatalog::new(
            &discovery(&["claude-haiku-4-5"]),
            Some(&aliases),
            Some(&ceiling),
        );
        let ids = |subject| {
            parse(catalog.list(None, subject))["data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        // `coding` is Opus, outside the ceiling, except for the canary subject.
        assert_eq!(ids(None), ["claude-haiku-4-5", "fast"]);
        assert_eq!(ids(Some("canary")), ["claude-haiku-4-5", "coding", "fast"]);
    }

    #[test]
    fn an_id_that_is_also_an_alias_is_checked_as_the_alias_once() {
        // Requests for `claude-opus-4-6` run Opus 5.5.
        let aliases = Aliases::new(vec![
            Alias::new("claude-opus-4-6", "claude-opus-5-5", []).unwrap(),
        ])
        .unwrap();
        let catalog = ModelCatalog::new(&discovery(&["claude-opus-4-6"]), Some(&aliases), None);
        let count = |granted: &[&str]| {
            parse(catalog.list(Some(&patterns(granted)), None))["data"]
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!(count(&["claude-opus-4-*"]), 0);
        assert_eq!(count(&["claude-opus-*"]), 1);
    }
}
