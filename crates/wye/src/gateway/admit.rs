//! Body admission: model aliases, model permissions, and the output-token
//! ceiling, decided while the request body's `model` is held; and that model
//! with its place in the body, for a route that reads it.

use std::{ops::Range, sync::Arc};

use gateway_core::{
    admission::{self, BodyChecks, Refusal},
    api::Kind,
    policy::PolicyError,
};
use http::{HeaderMap, HeaderValue, Response, StatusCode, header::CONTENT_LENGTH};
use http_body_util::Limited;
use hyper::body::{Body, Incoming};

use super::{
    Gateway, ResBody, content_length,
    responses::{self, error, hold_error},
};
use crate::{
    request_body::{ClientBody, RequestBody, hold_until_model},
    usage_log::RequestInfo,
};

/// Why a body was not admitted, with Wye's answer.
pub(super) enum NotAdmitted {
    /// A refusal: the request breaks policy, or the hold could not take it.
    Refused(Response<ResBody>),
    /// Wye's own fault: the request was allowed, but Wye could not forward it.
    Fault(Response<ResBody>),
}

/// Where the `model` value is in the body as forwarded, and what it says:
/// the model that runs (an alias already resolved).
pub(super) struct ModelSpan {
    pub(super) span: Range<u64>,
    pub(super) model: Arc<str>,
}

impl Gateway {
    /// Resolves model aliases and checks the request body against model
    /// permissions and the output-token ceiling. Without any of them, and on
    /// a route that does not read the model, the body passes untouched;
    /// otherwise it is held until its `model` is read, then replayed (with an
    /// alias replaced by its model, and `headers`' `content-length` adjusted)
    /// and, for permissions and ceilings, checked as it streams.
    ///
    /// What goes to an endpoint Wye doesn't know can be a file of any size.
    /// Wye keeps nothing of it, so it needs no limit.
    pub(super) async fn admit_body(
        &self,
        body: Incoming,
        info: &mut RequestInfo,
        headers: &mut HeaderMap,
    ) -> Result<(RequestBody<ClientBody>, Option<ModelSpan>), Box<NotAdmitted>> {
        let api = info.endpoint.api;
        if info.endpoint.kind == Kind::Other {
            return Ok((RequestBody::new(Limited::new(body, usize::MAX)), None));
        }
        let refuse = |refusal| Box::new(NotAdmitted::Refused(responses::refuse(api, &refusal)));
        let limit = self.max_request_body_bytes;
        if content_length(headers).is_some_and(|len| len > limit as u64) {
            return Err(refuse(Refusal::TooLarge));
        }
        let mut body = Limited::new(body, limit);
        let route = self.routes.get(api);
        let checks = BodyChecks::new(
            self.models.as_deref(),
            self.max_output_tokens,
            self.aliases.as_ref(),
            info.identity.as_deref(),
            info.endpoint.kind,
            route.is_some_and(|r| r.route.reads_model()),
        );
        if !checks.hold(headers).map_err(refuse)? {
            return Ok((RequestBody::new(body), None));
        }
        admission::check_readable(headers).map_err(refuse)?;
        let mut held = hold_until_model(
            &mut body,
            api,
            &self.held_bytes,
            self.max_total_held_bytes,
            checks.output_ceiling,
        )
        .await
        .map_err(|e| Box::new(NotAdmitted::Refused(hold_error(api, e))))?;
        if !checks.checks_rest() {
            held.skip_rest_check();
        }
        // Permissions and pricing apply to the model that runs.
        let subject = info.identity.as_ref().map(|i| &*i.subject);
        let resolved = held
            .model()
            .and_then(|sent| checks.resolve(sent, subject))
            .map(|(name, model)| (Arc::clone(name), Arc::clone(model)));
        if let Some((name, _)) = &resolved {
            info.requested_model = Some(Arc::clone(name));
        }
        match held.model() {
            Some(sent) => {
                let model = resolved.as_ref().map_or(sent, |(_, model)| &**model);
                checks.permit(model, sent).map_err(refuse)?;
            }
            None if checks.needs_model() => {
                return Err(refuse(Refusal::Invalid(PolicyError::Missing)));
            }
            None => {}
        }
        if let Some((_, model)) = &resolved {
            let spliced = self
                .alias_models
                .get(model)
                .and_then(|bytes| held.splice_model(bytes.clone()));
            let Some(delta) = spliced else {
                return Err(Box::new(NotAdmitted::Fault(error(
                    api,
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "api_error",
                    "model alias could not be applied",
                ))));
            };
            adjust_content_length(headers, delta);
        }
        let body_read = held.ended() || body.is_end_stream();
        checks
            .check_output_ceiling(api, held.max_output_tokens(), body_read)
            .map_err(refuse)?;
        let model_span = checks
            .route_reads_model
            .then(|| {
                let start = held.model_span()?.start;
                let model: Arc<str> = match &resolved {
                    Some((_, model)) => Arc::clone(model),
                    None => Arc::from(held.model()?),
                };
                Some(ModelSpan {
                    span: start..start + model.len() as u64,
                    model,
                })
            })
            .flatten();
        Ok((RequestBody::after_hold(held, body), model_span))
    }
}

/// Keeps a declared `content-length` true after the body changed by `delta`
/// bytes; a chunked body has none to fix.
fn adjust_content_length(headers: &mut HeaderMap, delta: i64) {
    if delta == 0 {
        return;
    }
    let Some(len) = content_length(headers) else {
        return;
    };
    if let Some(len) = len.checked_add_signed(delta) {
        headers.insert(CONTENT_LENGTH, HeaderValue::from(len));
    }
}
