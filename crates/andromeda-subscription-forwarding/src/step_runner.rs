//! What runs a step of a subscription apart from the request or notification
//! that called for it.
//!
//! Everything a step has to do is recorded before it starts: the transaction of
//! the change owes the companion and the copies an update, or the withdrawn
//! copies their deletion. So nobody has to wait for a step to end. A client is
//! answered once its step has ended or a bounded time has passed, whichever
//! comes first, and the step goes on after the answer. The bound keeps the wait
//! below the time a peer gives a forwarded request: a broker that placed its
//! copy here is answered in time while a source of this broker hangs, so its
//! copy counts as taken, and the bound holds at every broker of a chain.
//!
//! A step ends with the tenant's runtime as well. It is dropped where it
//! stands, since waiting for a source could outlast the shutdown, and what it
//! left undone stays owed for the background pass of the next run.

use crate::error::SubscriptionForwardingError;
use futures::future::BoxFuture;
use tracing::{Instrument, Span, warn};

/// Runs the steps of one tenant's subscriptions apart from whoever calls for
/// them, for as long as the tenant's runtime stands.
pub trait StepRunner: Send + Sync + 'static {
    /// Run `step`, and return once it has ended or the caller has waited for it
    /// as long as this runner has it wait.
    ///
    /// `step` goes on when the caller stops waiting. The runner may end it where
    /// it stands, and after that starts no other.
    fn run<'runner>(&'runner self, step: BoxFuture<'static, ()>) -> BoxFuture<'runner, ()>;
}

/// `work` as a step for a [`StepRunner`].
///
/// A failure is logged. What the step did not do is owed, so its failure is
/// nothing the caller can act on.
pub(crate) fn step_of(work: impl Future<Output = Result<(), SubscriptionForwardingError>> + Send + 'static) -> BoxFuture<'static, ()> {
    let logged = async move {
        if let Err(error) = work.await {
            warn!(%error, "a step of a subscription failed; what it left is owed");
        }
    };
    Box::pin(logged.instrument(Span::current()))
}
