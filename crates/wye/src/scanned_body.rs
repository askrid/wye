//! A request body that feeds the bytes hyper sends upstream to the upgrade
//! check's scanner, without changing or delaying them, and leaves what it
//! found in a [`Slot`] when the body ends, for the usage record.

use std::{
    pin::Pin,
    task::{Context, Poll},
};

use bytes::Bytes;
use gateway_core::upgrade::{Findings, UpgradeScanner};
use hyper::body::{Body, Frame, SizeHint};

use crate::Slot;

/// Upgrade-check findings of one request body.
pub(crate) type UpgradeSlot = Slot<Findings>;

/// `inner`, scanned when a slot is given.
pub(crate) struct ScannedBody<B> {
    inner: B,
    /// Boxed so the wrapper stays small when the scan is off.
    scan: Option<(Box<UpgradeScanner>, UpgradeSlot)>,
}

impl<B> ScannedBody<B> {
    pub(crate) fn new(inner: B, slot: Option<UpgradeSlot>) -> Self {
        Self {
            inner,
            scan: slot.map(|slot| (Box::default(), slot)),
        }
    }

    fn finish(&mut self) {
        if let Some((scanner, slot)) = self.scan.take() {
            let _ = slot.set(scanner.findings());
        }
    }
}

impl<B> Body for ScannedBody<B>
where
    B: Body<Data = Bytes> + Unpin,
{
    type Data = Bytes;
    type Error = B::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, B::Error>>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.inner).poll_frame(cx);
        if let Some((scanner, _)) = this.scan.as_mut() {
            match &polled {
                Poll::Ready(Some(Ok(frame))) => {
                    if let Some(data) = frame.data_ref() {
                        scanner.feed(data);
                    }
                    // With a known length, hyper stops polling once the body
                    // reports its end and never sees `Ready(None)`.
                    if this.inner.is_end_stream() {
                        this.finish();
                    }
                }
                Poll::Ready(None) => this.finish(),
                Poll::Ready(Some(Err(_))) | Poll::Pending => {}
            }
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}
