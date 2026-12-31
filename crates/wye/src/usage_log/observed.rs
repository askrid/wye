//! The response body wrapper that observes usage and emits one record.

use std::{
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use bytes::Bytes;
use gateway_core::usage::UsageScanner;
use http::{HeaderValue, StatusCode};
use hyper::body::{Body, Frame, SizeHint};

use super::{Outcome, RequestInfo, Seen, UsageLog};
use crate::{BoxError, gauge::Reserved, upstream::UpstreamError};

/// Sent when a successful Messages event stream fails at an event boundary
/// (an idle timeout or a broken upstream body), so the client sees a
/// retryable API error instead of a dropped connection. Anthropic's streams
/// report mid-stream overload the same way. A Responses stream just ends:
/// Codex and the OpenAI SDKs retry a stream that ends before its terminal
/// event.
const STALLED_EVENT: &[u8] = b"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"upstream stream stalled or broke; retry the request\"}}\n\n";

/// Response body wrapper that observes usage and emits a record on drop.
pub(crate) struct Observed<B> {
    inner: B,
    /// Present for successful responses of endpoints whose answers cost
    /// something.
    scanner: Option<UsageScanner>,
    /// The bytes forwarded so far end at an SSE event boundary.
    at_boundary: bool,
    /// The stream was closed with [`STALLED_EVENT`].
    closed: bool,
    info: Option<RequestInfo>,
    status: StatusCode,
    headers_after: Duration,
    /// Set by the first chunk that has any of the model's own words.
    first_token_after: Option<Duration>,
    outcome: Outcome,
    log: UsageLog,
    /// The request's concurrency permit, released when the response body is dropped.
    _permit: Reserved,
}

impl<B: Body> Observed<B> {
    pub(crate) fn new(
        inner: B,
        info: RequestInfo,
        status: StatusCode,
        content_type: Option<&HeaderValue>,
        log: UsageLog,
        permit: Reserved,
    ) -> Self {
        let headers_after = info.started.elapsed();
        let api = info.endpoint.api;
        let scanner = match content_type.map(HeaderValue::as_bytes) {
            _ if !status.is_success() || !info.endpoint.costs() => None,
            Some(t) if t.starts_with(b"text/event-stream") => Some(UsageScanner::new(api)),
            Some(t) if t.starts_with(b"application/json") => Some(UsageScanner::json(api)),
            _ => Some(UsageScanner::Mute),
        };
        // hyper never polls a body that is already at its end (a 204, a
        // `content-length: 0`): it is delivered with the headers.
        let outcome = if inner.is_end_stream() {
            Outcome::Completed
        } else {
            Outcome::Cancelled
        };
        Self {
            inner,
            scanner,
            at_boundary: true,
            closed: false,
            info: Some(info),
            status,
            headers_after,
            first_token_after: None,
            outcome,
            log,
            _permit: permit,
        }
    }
}

impl<B> Body for Observed<B>
where
    B: Body<Data = Bytes, Error = BoxError> + Unpin,
{
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = self.get_mut();
        if this.closed {
            return Poll::Ready(None);
        }
        let polled = Pin::new(&mut this.inner).poll_frame(cx);
        match &polled {
            Poll::Ready(Some(Ok(frame))) => {
                if let (Some(scanner), Some(data)) = (this.scanner.as_mut(), frame.data_ref()) {
                    scanner.feed(data);
                    if this.first_token_after.is_none() && scanner.has_output() {
                        this.first_token_after = this.info.as_ref().map(|i| i.started.elapsed());
                    }
                    if !data.is_empty() {
                        this.at_boundary = data.ends_with(b"\n\n") || data.ends_with(b"\r\n\r\n");
                    }
                }
                // With a known length, hyper stops polling once the body reports its end
                // and never sees `Ready(None)`; and the client connection stops once the
                // declared length is written, while an HTTP/2 upstream may still have its
                // end-of-stream frame to send. Trailers are the last frame it polls.
                if frame.is_trailers()
                    || this.inner.is_end_stream()
                    || this.inner.size_hint().exact() == Some(0)
                {
                    this.outcome = Outcome::Completed;
                }
            }
            Poll::Ready(Some(Err(e))) => {
                this.outcome = Outcome::Truncated(UpstreamError::of_body(&**e));
                if matches!(this.scanner, Some(UsageScanner::Messages(_))) && this.at_boundary {
                    this.closed = true;
                    return Poll::Ready(Some(Ok(Frame::data(Bytes::from_static(STALLED_EVENT)))));
                }
            }
            Poll::Ready(None) => this.outcome = Outcome::Completed,
            Poll::Pending => {}
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.closed || self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl<B> Drop for Observed<B> {
    fn drop(&mut self) {
        let Some(info) = self.info.take() else { return };
        let seen = Seen {
            headers_after: self.headers_after,
            first_token_after: self.first_token_after,
            scanned: self.scanner.take().map(UsageScanner::finish),
        };
        self.log.record(info, self.status, self.outcome, Some(seen));
    }
}
