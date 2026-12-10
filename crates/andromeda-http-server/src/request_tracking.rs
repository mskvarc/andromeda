//! Keeping a connection busy from the start of each request until its response
//! has been sent.
//!
//! A connection is idle only between requests, so its idle time starts when
//! the last response in flight ends, not when the handler returns: a large
//! response is still being written long after that. The response body carries
//! the record of its request, and the HTTP server drops the body once the
//! response has been sent, or abandoned with its connection. This module owns
//! that body; the connection's service begins the record and hands it over.

use crate::connection_clock::ActiveRequest;
use axum::{
    body::{Body, Bytes, HttpBody},
    response::Response,
};
use http_body::{Frame, SizeHint};
use std::{
    pin::Pin,
    task::{Context, Poll},
};

/// `response`, its body keeping `active` in flight until the body is dropped.
pub(crate) fn tracked(response: Response, active: ActiveRequest) -> Response {
    response.map(|body| Body::new(TrackedBody { body, _active: active }))
}

/// A response body that keeps its request in flight until it is dropped.
struct TrackedBody {
    /// The response body itself.
    body: Body,
    /// The request the body answers, in flight until the body is dropped.
    _active: ActiveRequest,
}

impl HttpBody for TrackedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        Pin::new(&mut self.get_mut().body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        connection_clock::{ConnectionClock, Phase},
        request_tracking::tracked,
    };
    use axum::{
        body::{HttpBody, to_bytes},
        response::{IntoResponse, Response},
    };
    use pretty_assertions::assert_eq;
    use std::num::NonZeroUsize;

    /// Answer one request on `clock`'s connection with `answered` as the body.
    fn answer(clock: &ConnectionClock) -> Response {
        tracked("answered".into_response(), clock.request_began())
    }

    #[tokio::test]
    async fn the_connection_stays_busy_until_the_response_body_is_dropped() {
        let clock = ConnectionClock::opened();
        let response = answer(&clock);
        assert_eq!(clock.phase(), Phase::Busy { requests: NonZeroUsize::MIN });
        drop(response);
        assert!(matches!(clock.phase(), Phase::Idle { .. }), "{:?}", clock.phase());
    }

    #[tokio::test]
    async fn the_tracked_body_keeps_its_length_and_content() {
        let clock = ConnectionClock::opened();
        let response = answer(&clock);
        assert_eq!(response.body().size_hint().exact(), Some(8));
        let content = to_bytes(response.into_body(), 64).await.expect("the body is read");
        assert_eq!(content.as_ref(), b"answered");
    }
}
