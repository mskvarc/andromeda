//! The wall-clock bound on one request.
//!
//! ETSI GS CIM 009 v1.9.1 clause 5.5.6 has an operation that cannot complete,
//! a database timeout included, raise `InternalError`, which Table 6.3.2-1
//! answers with 500. A request still in flight past its deadline is answered
//! with that problem document, and its handler future is dropped with whatever
//! store connections it held.
//!
//! A request whose client has not finished sending its body by then is the
//! client's failure, not the broker's: RFC 9110 clause 15.5.9 answers it 408
//! and has the server close the connection. The body is left unread, so the
//! TCP listener announces that close over HTTP/1.x as it does for every
//! response to unread content; HTTP/2 and HTTP/3 end only the stream.

use crate::stack::body_arrival::{BodyArrival, HeldUpBy};
use andromeda_failure_classification::classified_report::ClassifiedReport;
use andromeda_http_extraction::addressed_uri::addressed_request_uri;
use andromeda_http_response::problem_response::ProblemResponse;
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
use axum::{
    body::Body,
    http::{Request, Response, Uri},
    response::IntoResponse,
};
use http_body_util::Either;
use pin_project::pin_project;
use std::{
    mem,
    pin::Pin,
    task::{Context, Poll, ready},
    time::Duration,
};
use thiserror::Error;
use tokio::time::{Timeout, timeout};
use tower::{Layer, Service};

/// The longest one request may run before it is answered as failed, and the
/// layer that answers a request still running once it passes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RequestDeadline(Duration);

impl RequestDeadline {
    /// A deadline of `limit` from the moment the request reaches the layer.
    #[must_use]
    pub(super) const fn new(limit: Duration) -> RequestDeadline {
        RequestDeadline(limit)
    }
}

impl<S> Layer<S> for RequestDeadline {
    type Service = RequestDeadlineService<S>;

    fn layer(&self, inner: S) -> RequestDeadlineService<S> {
        RequestDeadlineService { deadline: *self, inner }
    }
}

/// A service whose every request is answered by its deadline: by the wrapped
/// service, or failed in its place once the deadline passes.
#[derive(Clone, Copy, Debug)]
pub(super) struct RequestDeadlineService<S> {
    /// The deadline every request runs under.
    deadline: RequestDeadline,
    /// The wrapped service.
    inner: S,
}

impl<S, ResponseBody> Service<Request<Body>> for RequestDeadlineService<S>
where
    S: Service<Request<Body>, Response = Response<ResponseBody>>,
{
    type Response = Response<Either<ResponseBody, Body>>;
    type Error = S::Error;
    type Future = RequestDeadlineFuture<S::Future>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), S::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request<Body>) -> RequestDeadlineFuture<S::Future> {
        let instance = addressed_request_uri(&request);
        let (request, arrival) = BodyArrival::watch(request);
        RequestDeadlineFuture {
            answer: Some(timeout(self.deadline.0, self.inner.call(request))),
            deadline: self.deadline,
            instance,
            arrival,
        }
    }
}

/// The wrapped service's answer, raced against the request's deadline.
///
/// Once the deadline answers, the wrapped service's future is dropped before
/// the answer leaves, so what the handler held is released while the layers
/// outside the deadline still see the request in flight.
#[pin_project]
pub(super) struct RequestDeadlineFuture<F> {
    /// The wrapped service's answer, bounded by the deadline; `None` once the
    /// deadline has answered and the wrapped service's future is dropped.
    #[pin]
    answer: Option<Timeout<F>>,
    /// The deadline the request runs under.
    deadline: RequestDeadline,
    /// The request's own URI, the `instance` of a failure answer.
    instance: Uri,
    /// The watch on whether the client has finished sending the body.
    arrival: BodyArrival,
}

impl<F, ResponseBody, E> Future for RequestDeadlineFuture<F>
where
    F: Future<Output = Result<Response<ResponseBody>, E>>,
{
    type Output = Result<Response<Either<ResponseBody, Body>>, E>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut request = self.project();
        let outcome = match request.answer.as_mut().as_pin_mut() {
            Some(answer) => ready!(answer.poll(cx)),
            None => return Poll::Pending,
        };
        Poll::Ready(match outcome {
            Ok(answered) => answered.map(|response| response.map(Either::Left)),
            Err(_elapsed) => {
                request.answer.set(None);
                Ok(deadline_answer(request.arrival.held_up_by(), *request.deadline, mem::take(request.instance)).map(Either::Right))
            }
        })
    }
}

/// A request ran past its deadline without being answered.
#[derive(Clone, Copy, Debug, Error)]
#[error("the request did not complete within {} ms", .0.as_millis())]
struct DeadlinePassed(Duration);

/// A request body was still arriving when the deadline passed.
#[derive(Clone, Copy, Debug, Error)]
#[error("the request body did not arrive within {} ms", .0.as_millis())]
struct BodyLate(Duration);

/// The answer to `instance` once `deadline` passed first: 408 `RequestTimeout`
/// while the stack waits on the client for more of the body, 500
/// `InternalError` otherwise.
fn deadline_answer(held_up_by: HeldUpBy, deadline: RequestDeadline, instance: Uri) -> Response<Body> {
    match held_up_by {
        HeldUpBy::Broker => ProblemResponse::classified(
            ClassifiedReport::public(NgsiLdErrorType::InternalError, DeadlinePassed(deadline.0).to_string()),
            instance,
        )
        .into_response(),
        HeldUpBy::Client => ProblemResponse::classified(
            ClassifiedReport::public(NgsiLdErrorType::RequestTimeout, BodyLate(deadline.0).to_string()),
            instance,
        )
        .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use crate::stack::request_deadline::RequestDeadline;
    use andromeda_http_middleware::exchange_hook::{ExchangeHook, ExchangeHookLayer};
    use axum::{
        Router,
        body::{Body, Bytes, to_bytes},
        extract::Request,
        http::{Error as RequestBuildError, Response, StatusCode, Version, header::CONTENT_TYPE},
        routing::{get, post},
    };
    use futures::stream::{StreamExt, iter, pending as pending_stream};
    use serde_json::Value;
    use std::{
        convert::Infallible,
        error::Error,
        future::pending,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };
    use tower::{ServiceBuilder, ServiceExt};

    fn bounded(router: Router, limit: Duration) -> Router {
        router.layer(RequestDeadline::new(limit))
    }

    /// Raises its flag once dropped, standing in for the rows and connections a
    /// handler holds.
    struct Held(Arc<AtomicBool>);

    impl Drop for Held {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// Records, as a response passes it, whether the handler's state was
    /// already released.
    #[derive(Clone, Debug)]
    struct ReleaseObserver {
        released: Arc<AtomicBool>,
        released_at_response: Arc<AtomicBool>,
    }

    impl ExchangeHook for ReleaseObserver {
        type Carried = (Arc<AtomicBool>, Arc<AtomicBool>);

        fn on_request<B>(&self, _request: &mut Request<B>) -> Self::Carried {
            (Arc::clone(&self.released), Arc::clone(&self.released_at_response))
        }

        fn on_response<B>((released, released_at_response): Self::Carried, _response: &mut Response<B>) {
            released_at_response.store(released.load(Ordering::SeqCst), Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn a_request_outliving_its_deadline_has_released_what_its_handler_held_when_answered() -> Result<(), Box<dyn Error>> {
        let released = Arc::new(AtomicBool::new(false));
        let released_at_response = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&released);
        let handler = move || {
            let held = Held(Arc::clone(&flag));
            async move {
                let _held = held;
                pending::<StatusCode>().await
            }
        };
        let observer = ReleaseObserver {
            released,
            released_at_response: Arc::clone(&released_at_response),
        };
        let service = ServiceBuilder::new()
            .layer(ExchangeHookLayer::new(observer))
            .layer(RequestDeadline::new(Duration::from_millis(20)))
            .service(Router::new().route("/ngsi-ld/v1/entities", get(handler)));
        let response = service.oneshot(Request::get("/ngsi-ld/v1/entities?georel=near").body(Body::empty())?).await?;
        pretty_assertions::assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(
            released_at_response.load(Ordering::SeqCst),
            "the handler still held its state when the answer passed the layers outside the deadline"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_request_outliving_its_deadline_is_answered_with_an_internal_error_problem() -> Result<(), Box<dyn Error>> {
        let router = bounded(
            Router::new().route("/ngsi-ld/v1/entities", get(pending::<StatusCode>)),
            Duration::from_millis(20),
        );
        let response = router.oneshot(Request::get("/ngsi-ld/v1/entities?type=Room").body(Body::empty())?).await?;
        pretty_assertions::assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        pretty_assertions::assert_eq!(
            response.headers().get(CONTENT_TYPE).and_then(|value| value.to_str().ok()),
            Some("application/json")
        );
        let problem: Value = serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await?)?;
        pretty_assertions::assert_eq!(problem["type"], "https://uri.etsi.org/ngsi-ld/errors/InternalError");
        pretty_assertions::assert_eq!(problem["status"], 500);
        pretty_assertions::assert_eq!(problem["instance"], "/ngsi-ld/v1/entities?type=Room");
        pretty_assertions::assert_eq!(problem["detail"], "the request did not complete within 20 ms");
        Ok(())
    }

    /// The client sends the start of the body and then nothing more; the
    /// handler reads the body before it answers, as every payload handler does.
    fn stalled_body_request(version: Version) -> Result<Request, RequestBuildError> {
        let chunks = iter([Ok::<_, Infallible>(Bytes::from_static(b"{"))]).chain(pending_stream());
        Request::post("/ngsi-ld/v1/entities").version(version).body(Body::from_stream(chunks))
    }

    fn reading_router(limit: Duration) -> Router {
        bounded(
            Router::new().route("/ngsi-ld/v1/entities", post(|body: Bytes| async move { (StatusCode::CREATED, body) })),
            limit,
        )
    }

    #[tokio::test]
    async fn a_body_still_arriving_at_the_deadline_is_answered_with_a_request_timeout_problem() -> Result<(), Box<dyn Error>> {
        let response = reading_router(Duration::from_millis(20))
            .oneshot(stalled_body_request(Version::HTTP_11)?)
            .await?;
        pretty_assertions::assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        let problem: Value = serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await?)?;
        pretty_assertions::assert_eq!(problem["type"], "https://uri.etsi.org/ngsi-ld/errors/RequestTimeout");
        pretty_assertions::assert_eq!(problem["title"], "Request timeout");
        pretty_assertions::assert_eq!(problem["status"], 408);
        pretty_assertions::assert_eq!(problem["instance"], "/ngsi-ld/v1/entities");
        pretty_assertions::assert_eq!(problem["detail"], "the request body did not arrive within 20 ms");
        Ok(())
    }

    #[tokio::test]
    async fn a_body_read_whole_before_a_handler_outlives_the_deadline_is_answered_with_an_internal_error() -> Result<(), Box<dyn Error>> {
        let router = bounded(
            Router::new().route("/ngsi-ld/v1/entities", post(|_body: Bytes| pending::<StatusCode>())),
            Duration::from_millis(20),
        );
        let response = router.oneshot(Request::post("/ngsi-ld/v1/entities").body(Body::from("{}"))?).await?;
        pretty_assertions::assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        Ok(())
    }

    #[tokio::test]
    async fn a_body_arriving_within_the_deadline_keeps_the_handler_answer() -> Result<(), Box<dyn Error>> {
        let response = reading_router(Duration::from_secs(30))
            .oneshot(Request::post("/ngsi-ld/v1/entities").body(Body::from("{}"))?)
            .await?;
        pretty_assertions::assert_eq!(response.status(), StatusCode::CREATED);
        pretty_assertions::assert_eq!(to_bytes(response.into_body(), usize::MAX).await?, Bytes::from_static(b"{}"));
        Ok(())
    }

    #[tokio::test]
    async fn a_request_answered_within_its_deadline_keeps_its_own_answer() -> Result<(), Box<dyn Error>> {
        let router = bounded(Router::new().route("/probe", get(|| async { StatusCode::NO_CONTENT })), Duration::from_secs(30));
        let response = router.oneshot(Request::get("/probe").body(Body::empty())?).await?;
        pretty_assertions::assert_eq!(response.status(), StatusCode::NO_CONTENT);
        Ok(())
    }
}
