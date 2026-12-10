//! Bound one NGSI-LD request as a single clause 5.13.3.5 counting operation.
//!
//! A single request resolves the same `@context` several times internally: a
//! write is screened (clause 5.5.4) and then expanded again for storage. Without
//! a scope each internal resolution would be a separate `numberOfHits`, so the
//! count would report the broker's plumbing rather than the client-visible
//! "number of times the @context was found in the storage". The scope collapses
//! them: it counts the first access of each context URL within it and folds
//! the rest in.

use andromeda_jsonld::operation_hit_scope::{OperationHits, run_in_operation_scope};
use std::task::{Context, Poll};
use tokio::task::futures::TaskLocalFuture;
use tower::{Layer, Service};

/// The layer running every request within one operation scope, so its context
/// resolutions count once per URL (clause 5.13.3.5).
#[derive(Clone, Copy, Debug, Default)]
pub struct OperationHitScopeLayer;

impl<S> Layer<S> for OperationHitScopeLayer {
    type Service = OperationHitScopeService<S>;

    fn layer(&self, inner: S) -> OperationHitScopeService<S> {
        OperationHitScopeService { inner }
    }
}

/// A service whose every answer runs within an operation scope of its own.
#[derive(Clone, Copy, Debug)]
pub struct OperationHitScopeService<S> {
    /// The wrapped service.
    inner: S,
}

impl<S, R> Service<R> for OperationHitScopeService<S>
where
    S: Service<R>,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = TaskLocalFuture<OperationHits, S::Future>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), S::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: R) -> TaskLocalFuture<OperationHits, S::Future> {
        run_in_operation_scope(self.inner.call(request))
    }
}
