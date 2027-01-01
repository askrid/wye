//! Forwarding a proxied request: the concurrency permit, body admission,
//! sampling, the upstream choice and failover, and the response or Wye's own
//! error answer, recorded by whose it is.

use std::time::Duration;
use tokio::sync::oneshot::error::TryRecvError;

use gateway_core::{
    admission,
    api::{Api, Kind},
    route::{FAILOVER_MAX_BODY_BYTES, FailoverReason, Ranking, affinity_key, sampled},
};
use http::{
    HeaderValue, Request, Response,
    header::{CONTENT_LENGTH, CONTENT_TYPE},
};
use http_body_util::Either;
use hyper::body::Incoming;

use super::{
    ApiRoute, Gateway, ResBody,
    admit::Model,
    content_length,
    responses::{forward_error, overloaded, refuse},
};
use crate::{
    failover::{FailoverBody, Handback, Resend},
    request_body::{ClientBody, RequestBody},
    scanned_body::UpgradeSlot,
    upstream::{ForwardError, UpstreamBody, UpstreamError},
    usage_log::{Observed, RejectedAttempt, RequestInfo, Unanswered, UsageLog},
};

/// How long a rejected attempt may take to hand its body back: hyper drops a
/// fully sent body as the response arrives, so this is a race, not a wait.
const HANDBACK_WAIT: Duration = Duration::from_millis(100);

impl Gateway {
    pub(super) async fn forward(
        &self,
        req: Request<Incoming>,
        info: RequestInfo,
        log: &UsageLog,
    ) -> Response<ResBody> {
        let api = info.endpoint.api;
        let Some(permit) = self.in_flight.try_reserve(self.max_concurrent_requests) else {
            return log.refused(
                info,
                overloaded(api, "gateway is at its concurrent request limit"),
            );
        };
        // The awaits below read the body and wait for the upstream; if the
        // client leaves meanwhile, hyper drops this future and `pending`
        // records the request.
        let mut pending = Unanswered::new(info, log);
        let Some(route) = self.routes.get(api) else {
            unreachable!("own_answer refuses endpoints without a route")
        };
        let (parts, body) = req.into_parts();
        let admitted = self
            .admit_body(body, pending.info(), &parts.headers, &route.route)
            .await;
        let (body, model) = match admitted {
            Ok(admitted) => admitted,
            Err(refusal) => return log.refused(pending.answered(), *refusal),
        };
        let info = pending.info();
        // Cache affinity: prompt caches are per provider account.
        let key = affinity_key(
            info.agent.session_id.as_ref().map(HeaderValue::as_bytes),
            info.identity.as_ref().map(|i| &*i.subject),
        )
        .unwrap_or_default();
        let name = model.as_ref().map(|model| &*model.wanted.model);
        // The alias it was sent as, if any: what that maps to is config's
        // business.
        let sent = info.requested_model.as_deref().or(name);
        let kind = info.endpoint.kind;
        let ranking = match admission::choose(&route.route, kind, key, name, sent) {
            Ok(ranking) => ranking,
            Err(refusal) => return log.refused(pending.answered(), refuse(api, &refusal)),
        };
        self.sample(info);
        let result = self
            .attempts(route, ranking, parts, body, model, info)
            .await;
        let info = pending.answered();
        match result {
            Ok(res) => {
                let (parts, body) = res.into_parts();
                let content_type = parts.headers.get(CONTENT_TYPE);
                let body =
                    Observed::new(body, info, parts.status, content_type, log.clone(), permit);
                Response::from_parts(parts, Either::Right(body))
            }
            Err(e) => {
                let res = forward_error(api, e);
                match e {
                    ForwardError::Upstream(error) => log.upstream_error(info, error, res),
                    ForwardError::Body(_) => log.refused(info, res),
                }
            }
        }
    }

    /// Sends the request to the first upstream of its `ranking` and, after a
    /// rejection that proves it was not processed, to the next, as long as
    /// failover can resend the body.
    async fn attempts(
        &self,
        route: &ApiRoute,
        ranking: Ranking,
        parts: http::request::Parts,
        mut body: RequestBody<ClientBody>,
        mut model: Option<Model>,
        info: &mut RequestInfo,
    ) -> Result<Response<UpstreamBody<Incoming>>, ForwardError> {
        let received = content_length(&parts.headers);
        // Failover keeps the body for resending, unless it is declared too large.
        let failover =
            ranking.fails_over() && received.is_none_or(|len| len <= FAILOVER_MAX_BODY_BYTES);
        let configs = route.route.upstreams();
        if let (Some(model), Some(first)) = (&mut model, configs.get(ranking.first())) {
            model.name_for(first, |span, value| body.splice(span, value));
        }
        let (mut body, mut handback) = if failover {
            let (body, handback) = FailoverBody::kept(body, &self.kept_bytes, self.failover_bounds);
            (body, Some(handback))
        } else {
            (FailoverBody::once(body), None)
        };
        // `forward` rewrites the URI and credential headers per upstream, so
        // another attempt starts from a copy of the request as received.
        let copy = failover.then(|| copy_parts(&parts));
        let mut parts = Some(parts);
        let mut order = ranking.iter().peekable();
        loop {
            let (Some(index), Some(mut attempt)) = (
                order.next(),
                parts.take().or_else(|| copy.as_ref().map(copy_parts)),
            ) else {
                unreachable!("an attempt has an upstream and the request")
            };
            let Some(upstream) = route.upstreams.get(index) else {
                unreachable!("the route and its upstreams have the same length")
            };
            if let Some(len) = received.and_then(|len| model.as_ref()?.length(len)) {
                attempt
                    .headers
                    .insert(CONTENT_LENGTH, HeaderValue::from(len));
            }
            info.upstream = Some(upstream.id.clone());
            info.provider = upstream.provider;
            // The upgrade check reads the body once: on the first attempt that
            // sends it whole (a resend replays it from the start).
            let result = upstream
                .forward(
                    Request::from_parts(attempt, body),
                    model.as_ref().and_then(|model| model.path.as_deref()),
                    info.upgrade.clone().filter(|slot| slot.get().is_none()),
                )
                .await;
            let next = order.peek().and_then(|&i| configs.get(i));
            if let (Some(reason), Some(handback), Some(next)) =
                (rejection(&result), handback.as_mut(), next)
            {
                let cut = matches!(result, Err(ForwardError::Upstream(e))
                    if !e.before_connecting() && !e.refused_stream());
                let resend = handed_back(handback, cut).await.and_then(|mut resend| {
                    let named = model.as_mut().is_none_or(|model| {
                        model.name_for(next, |span, value| resend.splice(span, value))
                    });
                    named.then_some(resend)
                });
                if let Some(resend) = resend {
                    drop(result);
                    info.failovers.push(RejectedAttempt {
                        upstream: upstream.id.clone(),
                        reason,
                    });
                    (body, *handback) = FailoverBody::resume(resend, self.failover_bounds);
                    continue;
                }
            }
            return result;
        }
    }

    /// Whether the upgrade check reads this request's body: an Anthropic
    /// request of a sampled session, or of a sampled client when it names no
    /// session.
    fn sample(&self, info: &mut RequestInfo) {
        if let Some(check) = &self.upgrade_check
            && info.endpoint.api == Api::Messages
            && info.endpoint.kind != Kind::Other
            && sampled(
                affinity_key(
                    info.agent.session_id.as_ref().map(HeaderValue::as_bytes),
                    info.identity.as_ref().map(|i| &*i.subject),
                ),
                check.sample_percent,
            )
        {
            info.upgrade = Some(UpgradeSlot::default());
        }
    }
}

/// The failover reason `result` gives, if any. A lost connection qualifies
/// only if the attempt did not deliver the whole body (checked by
/// [`handed_back`]): a provider can reject early and close while the upload
/// runs, and an incomplete request cannot have been processed. A refused
/// HTTP/2 stream qualifies whatever the upstream received.
fn rejection(
    result: &Result<Response<UpstreamBody<Incoming>>, ForwardError>,
) -> Option<FailoverReason> {
    match result {
        Ok(res) => FailoverReason::of_status(res.status().as_u16()),
        Err(ForwardError::Upstream(e)) if e.refused_stream() => Some(FailoverReason::RefusedStream),
        Err(ForwardError::Upstream(UpstreamError::Timeout)) => None,
        Err(ForwardError::Upstream(_)) => Some(FailoverReason::Connect),
        Err(_) => None,
    }
}

/// The body a rejected attempt hands back: the bytes it sent plus the unread
/// rest, so a rejection during the upload moves on once hyper drops the body.
/// If the attempt still holds it after [`HANDBACK_WAIT`] (hyper still
/// writing), `None`: the rejection is answered as it is, because dropping the
/// answer first could lose both it and the body. Also `None` when the
/// connection was `cut` after the whole body was delivered.
async fn handed_back(
    handback: &mut Handback<RequestBody<ClientBody>>,
    cut: bool,
) -> Option<Resend<RequestBody<ClientBody>>> {
    let resend = match handback.try_recv() {
        Ok(resend) => Some(resend),
        // The attempt stopped keeping the body: nothing will come, and a
        // receiver that saw this must not be polled again.
        Err(TryRecvError::Closed) => None,
        Err(TryRecvError::Empty) => tokio::time::timeout(HANDBACK_WAIT, &mut *handback)
            .await
            .ok()
            .and_then(Result::ok),
    };
    resend.filter(|resend| !cut || !resend.sent_whole())
}

/// The request's method, URI, version, and headers; extensions are not
/// forwarded anyway.
fn copy_parts(parts: &http::request::Parts) -> http::request::Parts {
    let (mut copy, ()) = Request::new(()).into_parts();
    copy.method = parts.method.clone();
    copy.uri = parts.uri.clone();
    copy.version = parts.version;
    copy.headers = parts.headers.clone();
    copy
}
