//! A middleware that admits a request to the wrapped service or answers it
//! in the service's place.
//!
//! An admitted request may have been changed on its way in; a refused one
//! never reaches the wrapped service, and its answer is returned as the
//! service's own.

use axum::{http::Request, response::Response};
use pin_project::pin_project;
use std::{
    future::{Future, Ready, ready},
    pin::Pin,
    task::{Context, Poll},
};
use tower::{Layer, Service};

/// Decides, before the wrapped service runs, whether a request reaches it.
pub trait RequestGuard {
    /// `request` as the wrapped service is to see it.
    ///
    /// # Errors
    ///
    /// Returns the answer given in the wrapped service's place when the guard
    /// refuses the request.
    fn admit<B>(&self, request: Request<B>) -> Result<Request<B>, Response>;
}

/// The layer putting a [`RequestGuard`] in front of the service it wraps.
#[derive(Clone, Copy, Debug)]
pub struct RequestGuardLayer<G> {
    /// The guard every request passes.
    guard: G,
}

impl<G> RequestGuardLayer<G> {
    /// The layer admitting every request through `guard`.
    pub const fn new(guard: G) -> RequestGuardLayer<G> {
        RequestGuardLayer { guard }
    }
}

impl<G, S> Layer<S> for RequestGuardLayer<G>
where
    G: Clone,
{
    type Service = RequestGuardService<G, S>;

    fn layer(&self, inner: S) -> RequestGuardService<G, S> {
        RequestGuardService {
            guard: self.guard.clone(),
            inner,
        }
    }
}

/// A service every request reaches only through a [`RequestGuard`].
#[derive(Clone, Copy, Debug)]
pub struct RequestGuardService<G, S> {
    /// The guard every request passes.
    guard: G,
    /// The wrapped service.
    inner: S,
}

impl<G, S, B> Service<Request<B>> for RequestGuardService<G, S>
where
    G: RequestGuard,
    S: Service<Request<B>, Response = Response>,
{
    type Response = Response;
    type Error = S::Error;
    type Future = RequestGuardFuture<S::Future>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), S::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request<B>) -> RequestGuardFuture<S::Future> {
        let answer = match self.guard.admit(request) {
            Ok(admitted) => GuardedAnswer::Admitted {
                answer: self.inner.call(admitted),
            },
            Err(refusal) => GuardedAnswer::Refused { answer: ready(refusal) },
        };
        RequestGuardFuture { answer }
    }
}

/// The answer of a [`RequestGuardService`]: the wrapped service's, or the
/// guard's in its place.
#[pin_project]
pub struct RequestGuardFuture<F> {
    /// Who answers the request.
    #[pin]
    answer: GuardedAnswer<F>,
}

/// Who answers a guarded request.
#[pin_project(project = GuardedAnswerProjection)]
enum GuardedAnswer<F> {
    /// The wrapped service, for an admitted request.
    Admitted {
        /// The wrapped service's answer.
        #[pin]
        answer: F,
    },
    /// The guard, for a refused request.
    Refused {
        /// The guard's answer, ready from the start.
        answer: Ready<Response>,
    },
}

impl<F, E> Future for RequestGuardFuture<F>
where
    F: Future<Output = Result<Response, E>>,
{
    type Output = Result<Response, E>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.project().answer.project() {
            GuardedAnswerProjection::Admitted { answer } => answer.poll(cx),
            GuardedAnswerProjection::Refused { answer } => Pin::new(answer).poll(cx).map(Ok),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::request_guard::{RequestGuard, RequestGuardLayer};
    use axum::{
        http::{Request, StatusCode},
        response::{IntoResponse, Response},
    };
    use std::{
        convert::Infallible,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use tower::{Layer, Service, ServiceExt, service_fn};

    /// The extension the admitting guard inserts.
    #[derive(Clone, Copy, Debug)]
    struct Admitted;

    /// Admits every request, marked with [`Admitted`].
    #[derive(Clone, Copy, Debug)]
    struct AdmittingGuard;

    impl RequestGuard for AdmittingGuard {
        fn admit<B>(&self, mut request: Request<B>) -> Result<Request<B>, Response> {
            request.extensions_mut().insert(Admitted);
            Ok(request)
        }
    }

    /// Answers every request with 418.
    #[derive(Clone, Copy, Debug)]
    struct RefusingGuard;

    impl RequestGuard for RefusingGuard {
        fn admit<B>(&self, _request: Request<B>) -> Result<Request<B>, Response> {
            Err(StatusCode::IM_A_TEAPOT.into_response())
        }
    }

    /// An inner service counting its calls and answering 200 when the request
    /// carries [`Admitted`], 500 otherwise.
    fn counting_inner(calls: &Arc<AtomicUsize>) -> impl Service<Request<()>, Response = Response, Error = Infallible> + Clone {
        let calls = Arc::clone(calls);
        service_fn(move |request: Request<()>| {
            calls.fetch_add(1, Ordering::SeqCst);
            let status = if request.extensions().get::<Admitted>().is_some() {
                StatusCode::OK
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            async move { Ok::<_, Infallible>(status.into_response()) }
        })
    }

    #[tokio::test]
    async fn guard_admitting_request_reaches_inner_service() {
        let calls = Arc::new(AtomicUsize::new(0));
        let response = RequestGuardLayer::new(AdmittingGuard)
            .layer(counting_inner(&calls))
            .oneshot(Request::new(()))
            .await
            .expect("the guarded service answers");
        pretty_assertions::assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_ne!(response.status(), StatusCode::IM_A_TEAPOT);
    }

    #[tokio::test]
    async fn guard_answering_request_skips_inner_service() {
        let calls = Arc::new(AtomicUsize::new(0));
        let response = RequestGuardLayer::new(RefusingGuard)
            .layer(counting_inner(&calls))
            .oneshot(Request::new(()))
            .await
            .expect("the guarded service answers");
        pretty_assertions::assert_eq!(calls.load(Ordering::SeqCst), 0);
        pretty_assertions::assert_eq!(response.status(), StatusCode::IM_A_TEAPOT);
    }

    #[tokio::test]
    async fn guard_changes_reach_inner_service() {
        let calls = Arc::new(AtomicUsize::new(0));
        let response = RequestGuardLayer::new(AdmittingGuard)
            .layer(counting_inner(&calls))
            .oneshot(Request::new(()))
            .await
            .expect("the guarded service answers");
        pretty_assertions::assert_eq!(response.status(), StatusCode::OK);
    }
}
