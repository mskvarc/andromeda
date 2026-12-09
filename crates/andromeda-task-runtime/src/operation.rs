//! The one shape every task operation takes once a task definition holds it.

use crate::{failure::TaskFailure, failure_report::FailureReport};
use std::{error::Error, future::Future, pin::Pin, sync::Arc};

/// A type-erased task operation: given the execution context of one attempt,
/// it runs the attempt to its output or to the report of its failure.
///
/// The operation's typed failure is rendered into a [`FailureReport`] where it
/// is erased, so drivers of unrelated tasks share one operation shape.
pub(crate) type Operation<Context, Output> = dyn Fn(Context) -> Pin<Box<dyn Future<Output = Result<Output, FailureReport>> + Send + 'static>> + Send + Sync;

/// Erase a composition's operation, rendering each typed failure it returns
/// into a [`FailureReport`].
pub(crate) fn erase<Context, Output, F, Fut, E>(operation: F) -> Arc<Operation<Context, Output>>
where
    F: Fn(Context) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Output, TaskFailure<E>>> + Send + 'static,
    E: Error,
{
    Arc::new(move |context| {
        let attempt = operation(context);
        Box::pin(async move { attempt.await.map_err(|failure| FailureReport::of(&failure)) })
    })
}

#[cfg(test)]
mod tests {
    use crate::{
        failure::{FailureClass, TaskFailure},
        operation::erase,
        runtime_failure::RuntimeFailure,
    };
    use pretty_assertions::assert_eq;
    use std::future;

    #[tokio::test]
    async fn an_erased_operation_passes_its_output_through() {
        let operation = erase(|context: u32| future::ready(Ok::<u32, TaskFailure<RuntimeFailure>>(context)));
        assert_eq!(operation(7).await, Ok(7));
    }

    #[tokio::test]
    async fn an_erased_operation_renders_its_typed_failure_into_a_report() {
        let operation = erase(|(): ()| future::ready(Err::<(), _>(TaskFailure::transient(RuntimeFailure::ResidentCompleted))));
        let report = operation(()).await.expect_err("the operation fails");
        assert_eq!(report.class(), FailureClass::Transient);
        assert_eq!(report.summary(), "resident task completed without cancellation");
    }
}
