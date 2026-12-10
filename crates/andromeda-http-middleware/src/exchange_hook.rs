//! A middleware run on both sides of an exchange: on the request before the
//! wrapped service sees it, and on the response once the service answers.
//!
//! A hook never answers in the service's place and never replaces a body, so
//! it fits anywhere in a stack, whatever request and response body types the
//! layers around it carry. What its request side learns reaches its response
//! side by value, inside the future, so nothing is shared between requests.

use axum::http::{Request, Response};
use pin_project::pin_project;
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, ready},
};
use tower::{Layer, Service};

/// One middleware run around every exchange of the service it wraps.
pub trait ExchangeHook {
    /// What the request side hands the response side.
    type Carried;

    /// Read or change `request` before the wrapped service sees it, and say
    /// what the response side needs to know.
    fn on_request<B>(&self, request: &mut Request<B>) -> Self::Carried;

    /// Finish `response`, the wrapped service's answer, with what the request
    /// side carried. Not run when the wrapped service fails; the default
    /// leaves the response as it is.
    fn on_response<B>(_carried: Self::Carried, _response: &mut Response<B>) {}
}

/// The layer running an [`ExchangeHook`] around the service it wraps.
#[derive(Clone, Copy, Debug)]
pub struct ExchangeHookLayer<H> {
    /// The hook every exchange runs through.
    hook: H,
}

impl<H> ExchangeHookLayer<H> {
    /// The layer running `hook` around every exchange.
    pub const fn new(hook: H) -> ExchangeHookLayer<H> {
        ExchangeHookLayer { hook }
    }
}

impl<H, S> Layer<S> for ExchangeHookLayer<H>
where
    H: Clone,
{
    type Service = ExchangeHookService<H, S>;

    fn layer(&self, inner: S) -> ExchangeHookService<H, S> {
        ExchangeHookService {
            hook: self.hook.clone(),
            inner,
        }
    }
}

/// A service with an [`ExchangeHook`] run around every exchange.
#[derive(Clone, Copy, Debug)]
pub struct ExchangeHookService<H, S> {
    /// The hook every exchange runs through.
    hook: H,
    /// The wrapped service.
    inner: S,
}

impl<H, S, RequestBody, ResponseBody> Service<Request<RequestBody>> for ExchangeHookService<H, S>
where
    H: ExchangeHook,
    S: Service<Request<RequestBody>, Response = Response<ResponseBody>>,
{
    type Response = Response<ResponseBody>;
    type Error = S::Error;
    type Future = ExchangeHookFuture<H, S::Future>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), S::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut request: Request<RequestBody>) -> ExchangeHookFuture<H, S::Future> {
        let carried = self.hook.on_request(&mut request);
        ExchangeHookFuture {
            answer: self.inner.call(request),
            carried: Some(carried),
        }
    }
}

/// The answer of an [`ExchangeHookService`]: the wrapped service's answer,
/// finished by the hook's response side.
#[pin_project]
pub struct ExchangeHookFuture<H, F>
where
    H: ExchangeHook,
{
    /// The wrapped service's answer.
    #[pin]
    answer: F,
    /// What the request side handed over; taken once the response side has
    /// run.
    carried: Option<H::Carried>,
}

impl<H, F, ResponseBody, E> Future for ExchangeHookFuture<H, F>
where
    H: ExchangeHook,
    F: Future<Output = Result<Response<ResponseBody>, E>>,
{
    type Output = Result<Response<ResponseBody>, E>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let projection = self.project();
        let mut response = ready!(projection.answer.poll(cx))?;
        if let Some(carried) = projection.carried.take() {
            H::on_response(carried, &mut response);
        }
        Poll::Ready(Ok(response))
    }
}

#[cfg(test)]
mod tests {
    use crate::exchange_hook::{ExchangeHook, ExchangeHookLayer};
    use axum::http::{HeaderValue, Request, Response, StatusCode};
    use std::{
        convert::Infallible,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    use tower::{Layer, ServiceExt, service_fn};

    /// The extension the marking hook inserts.
    #[derive(Clone, Copy, Debug)]
    struct Marked;

    /// Inserts [`Marked`] into every request.
    #[derive(Clone, Copy, Debug)]
    struct MarkingHook;

    impl ExchangeHook for MarkingHook {
        type Carried = ();

        fn on_request<B>(&self, request: &mut Request<B>) {
            request.extensions_mut().insert(Marked);
        }
    }

    /// Carries the request's `x-probe` value to the response's `x-echo`.
    #[derive(Clone, Copy, Debug)]
    struct EchoingHook;

    impl ExchangeHook for EchoingHook {
        type Carried = Option<HeaderValue>;

        fn on_request<B>(&self, request: &mut Request<B>) -> Option<HeaderValue> {
            request.headers().get("x-probe").cloned()
        }

        fn on_response<B>(carried: Option<HeaderValue>, response: &mut Response<B>) {
            if let Some(value) = carried {
                response.headers_mut().insert("x-echo", value);
            }
        }
    }

    /// Raises the flag it carries once its response side runs.
    #[derive(Clone, Debug)]
    struct FlaggingHook(Arc<AtomicBool>);

    impl ExchangeHook for FlaggingHook {
        type Carried = Arc<AtomicBool>;

        fn on_request<B>(&self, _request: &mut Request<B>) -> Arc<AtomicBool> {
            Arc::clone(&self.0)
        }

        fn on_response<B>(carried: Arc<AtomicBool>, _response: &mut Response<B>) {
            carried.store(true, Ordering::SeqCst);
        }
    }

    /// The failure the failing inner service answers with.
    #[derive(Debug, PartialEq, Eq)]
    struct InnerFailure(u8);

    #[tokio::test]
    async fn hook_runs_request_side_before_inner_service() {
        let inner = service_fn(|request: Request<()>| async move {
            let status = if request.extensions().get::<Marked>().is_some() {
                StatusCode::OK
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            let mut response = Response::new(());
            *response.status_mut() = status;
            Ok::<_, Infallible>(response)
        });
        let response = ExchangeHookLayer::new(MarkingHook)
            .layer(inner)
            .oneshot(Request::new(()))
            .await
            .expect("the hooked service answers");
        pretty_assertions::assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn hook_hands_carried_value_to_response_side() {
        let inner = service_fn(|_request: Request<()>| async { Ok::<_, Infallible>(Response::new(())) });
        let request = Request::builder().header("x-probe", "carried").body(()).expect("a valid request");
        let response = ExchangeHookLayer::new(EchoingHook)
            .layer(inner)
            .oneshot(request)
            .await
            .expect("the hooked service answers");
        pretty_assertions::assert_eq!(response.headers().get("x-echo"), Some(&HeaderValue::from_static("carried")));
    }

    #[tokio::test]
    async fn hook_leaves_inner_error_untouched() {
        let responded = Arc::new(AtomicBool::new(false));
        let inner = service_fn(|_request: Request<()>| async { Err::<Response<()>, _>(InnerFailure(7)) });
        let answer = ExchangeHookLayer::new(FlaggingHook(Arc::clone(&responded)))
            .layer(inner)
            .oneshot(Request::new(()))
            .await;
        pretty_assertions::assert_eq!(answer.err(), Some(InnerFailure(7)));
        assert!(!responded.load(Ordering::SeqCst), "the response side ran on a failed exchange");
    }
}
