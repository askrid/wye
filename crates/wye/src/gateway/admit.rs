//! Body admission: model aliases, model permissions, and the output-token
//! ceiling, decided while the request body's `model` is held; and that model
//! with its place in the body, which each upstream may name in another way.

use std::{ops::Range, sync::Arc};

use bytes::Bytes;
use gateway_core::{
    admission::{self, BodyChecks, Refusal},
    api::{ANTHROPIC_VERSION, Kind},
    config,
    naming::{self, Naming, Wanted},
    policy::PolicyError,
    route::Route,
};
use http::{HeaderMap, Response};
use http_body_util::Limited;
use hyper::body::{Body, Incoming};

use super::{
    Gateway, ResBody, content_length,
    responses::{self, hold_error},
};
use crate::{
    request_body::{ClientBody, RequestBody, hold_until_model},
    usage_log::RequestInfo,
};

/// The model of a request, and how that names it.
pub(super) struct Model {
    pub(super) wanted: Wanted,
    /// Where the body as received has its `"model": "…"`.
    at: Range<u64>,
    /// What it has there by now, if that's something else.
    now: Option<Bytes>,
    /// What stands in the place of the path and the query by now, if that's
    /// something else.
    pub(super) path: Option<String>,
}

impl Model {
    /// Lets the request name the model as `upstream` does, its body through
    /// `splice`, which puts a value in the place of a span. `false` if it can't.
    pub(super) fn name_for(
        &mut self,
        upstream: &config::Upstream,
        splice: impl FnOnce(&Range<u64>, Bytes) -> bool,
    ) -> bool {
        let Naming { in_body, path } = upstream.naming(&self.wanted);
        self.path = path;
        // What an earlier upstream wanted has to go again.
        let changed = self.now.is_some();
        let plain = || changed.then(|| naming::in_body("", &self.wanted.model));
        let value = in_body.or_else(plain);
        let Some(value) = value.filter(|value| Some(value.as_bytes()) != self.now.as_deref())
        else {
            return true;
        };
        let end = match &self.now {
            Some(now) => self.at.start + now.len() as u64,
            None => self.at.end,
        };
        let value = Bytes::from(value);
        let spliced = splice(&(self.at.start..end), value.clone());
        if spliced {
            self.now = Some(value);
        }
        spliced
    }

    /// How long a body of `received` bytes is by now, if that changed.
    pub(super) fn length(&self, received: u64) -> Option<u64> {
        let now = self.now.as_ref()?.len() as u64;
        Some((received + now).saturating_sub(self.at.end - self.at.start))
    }
}

impl Gateway {
    /// Resolves model aliases and checks the request body against model
    /// permissions and the output-token ceiling. Without any of them, and on
    /// a route that does not read the model, the body passes untouched;
    /// otherwise it is held until its `model` is read, then replayed and, for
    /// permissions and ceilings, checked as it streams. The error is Wye's
    /// refusal.
    ///
    /// What goes to an endpoint Wye doesn't know can be a file of any size.
    /// Wye keeps nothing of it, so it needs no limit.
    pub(super) async fn admit_body(
        &self,
        body: Incoming,
        info: &mut RequestInfo,
        headers: &HeaderMap,
        route: &Route,
    ) -> Result<(RequestBody<ClientBody>, Option<Model>), Box<Response<ResBody>>> {
        let api = info.endpoint.api;
        if info.endpoint.kind == Kind::Other {
            return Ok((RequestBody::new(Limited::new(body, usize::MAX)), None));
        }
        let refuse = |refusal| Box::new(responses::refuse(api, &refusal));
        let limit = self.max_request_body_bytes;
        if content_length(headers).is_some_and(|len| len > limit as u64) {
            return Err(refuse(Refusal::TooLarge));
        }
        let mut body = Limited::new(body, limit);
        let checks = BodyChecks::new(
            self.models.as_deref(),
            self.max_output_tokens,
            self.aliases.as_ref(),
            info.identity.as_deref(),
            info.endpoint,
            route,
        );
        if !checks.hold(headers).map_err(refuse)? {
            return Ok((RequestBody::new(body), None));
        }
        admission::check_readable(headers).map_err(refuse)?;
        let mut held = hold_until_model(
            &mut body,
            &checks,
            &self.held_bytes,
            self.max_total_held_bytes,
        )
        .await
        .map_err(|e| Box::new(hold_error(api, e)))?;
        if !checks.checks_rest() {
            held.skip_rest_check();
        }
        // Permissions and pricing apply to the model that runs.
        let subject = info.identity.as_ref().map(|i| &*i.subject);
        let alias = held.model().and_then(|sent| checks.resolve(sent, subject));
        if let Some((name, _)) = alias {
            info.requested_model = Some(Arc::clone(name));
        }
        match held.model() {
            Some(sent) => {
                let runs = alias.map_or(sent, |(_, model)| &**model);
                checks.permit(runs, sent).map_err(refuse)?;
            }
            None if checks.needs_model() => {
                return Err(refuse(Refusal::Invalid(PolicyError::Missing)));
            }
            None => {}
        }
        let body_read = held.ended() || body.is_end_stream();
        checks
            .check_output_ceiling(held.max_output_tokens(), body_read)
            .map_err(refuse)?;
        let name = match alias {
            Some((_, model)) => Some(Arc::clone(model)),
            None if checks.route_reads_model => held.model().map(Arc::from),
            None => None,
        };
        let model = name.zip(held.model_pair()).map(|(model, at)| Model {
            wanted: Wanted {
                model,
                aliased: alias.is_some(),
                kind: info.endpoint.kind,
                streamed: held.streams(),
                version: headers.get(ANTHROPIC_VERSION).cloned(),
            },
            at,
            now: None,
            path: None,
        });
        Ok((RequestBody::after_hold(held, body), model))
    }
}

#[cfg(test)]
mod tests {
    use gateway_core::config::Config;

    use super::*;

    /// Fails over from one provider to the next, and back.
    #[test]
    fn a_body_changes_only_where_the_next_provider_has_another_name() {
        let config = Config::from_toml_str(
            "[[upstreams]]\nprovider = \"anthropic\"\nprovider_key = { env = \"A\" }\n\
             [[upstreams]]\nprovider = \"bedrock\"\nbase_url = \"https://b.example\"\n\
             provider_key = { env = \"B\" }\n\
             [[upstreams]]\nprovider = \"vertex\"\nprovider_key = { env = \"V\" }\n\
             base_url = \"https://v.example/projects/p/locations/global\"\n",
        )
        .unwrap();
        let upstreams: Vec<_> = config.routes.upstreams().collect();
        let [anthropic, bedrock, vertex] = upstreams[..] else {
            panic!("three upstreams")
        };
        let original = r#""model" : "claude-opus-5-6""#;
        let (short, long, version) = (
            r#""model":"claude-opus-5-6""#,
            r#""model":"anthropic.claude-opus-5-6""#,
            r#""anthropic_version":"vertex-2023-10-16""#,
        );
        for (aliased, first) in [(false, original), (true, short)] {
            let mut body = format!("{{{original},\"stream\":true}}");
            let received = body.len() as u64;
            let mut model = Model {
                wanted: Wanted {
                    model: "claude-opus-5-6".into(),
                    aliased,
                    kind: Kind::Limited,
                    streamed: true,
                    version: None,
                },
                at: 1..1 + original.len() as u64,
                now: None,
                path: None,
            };
            let mut splices = 0;
            for (upstream, named) in [
                (anthropic, first),
                (anthropic, first),
                (bedrock, long),
                (bedrock, long),
                (vertex, version),
                (vertex, version),
                (anthropic, short),
                (anthropic, short),
            ] {
                assert!(model.name_for(upstream, |span, value| {
                    splices += 1;
                    let value = std::str::from_utf8(&value).unwrap();
                    body.replace_range(span.start as usize..span.end as usize, value);
                    true
                }));
                assert_eq!(body, format!("{{{named},\"stream\":true}}"));
                let changed = (splices > 0).then_some(body.len() as u64);
                assert_eq!(model.length(received), changed);
                assert_eq!(model.path.is_some(), upstream.id == vertex.id);
            }
            assert_eq!(splices, 3 + usize::from(aliased));

            // The span is split between what was sent and what is to come.
            assert!(!model.name_for(bedrock, |_, _| false));
            assert!(model.name_for(anthropic, |_, _| false), "it stayed");
        }
    }
}
