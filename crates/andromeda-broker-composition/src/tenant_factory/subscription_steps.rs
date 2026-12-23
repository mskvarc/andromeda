//! The steps that reach a tenant's context sources with subscription copies, as
//! work the tenant's runtime ends.

use andromeda_subscription_forwarding::step_runner::StepRunner;
use andromeda_task_runtime::stoppable_work::{StoppableWork, WaitedWork};
use futures::future::BoxFuture;
use std::time::Duration;
use tracing::{debug, error};

/// How long the steps that reach a tenant's context sources with subscription
/// copies hold what they claim, and how long a client waits for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct StepTiming {
    /// How long a copy placement holds its claim before the claim counts as
    /// abandoned.
    placement_lease: Duration,
    /// How long a request waits for the context sources before it is answered
    /// and its step goes on.
    patience: Duration,
}

impl StepTiming {
    /// The timing of a broker that ends a request after `request_deadline` and a
    /// forwarded one after `forwarding_timeout`.
    ///
    /// The lease is twice the request deadline. A placement sends one request,
    /// which the configuration keeps below the deadline, so a placement still
    /// under way never holds its claim that long.
    ///
    /// The patience is half the forwarding timeout. A peer that forwards a
    /// subscription here gives this broker its own forwarding timeout to answer,
    /// which is taken to be the same, so it is answered in time even while a
    /// context source of this broker does not answer. A source that answers
    /// within the patience has its copy when the client has its answer.
    pub(super) fn new(request_deadline: Duration, forwarding_timeout: Duration) -> StepTiming {
        StepTiming {
            placement_lease: request_deadline.saturating_mul(2),
            patience: forwarding_timeout / 2,
        }
    }
}

/// Runs the steps of one tenant's subscriptions apart from the requests that call
/// for them, until the tenant's runtime ends them.
///
/// Cloning yields another handle to the same steps.
#[derive(Clone, Debug)]
pub(crate) struct SubscriptionSteps {
    /// The steps under way.
    work: StoppableWork,
    /// How long they hold what they claim, and how long a caller waits for one.
    timing: StepTiming,
}

impl SubscriptionSteps {
    /// The runner of steps timed by `timing`.
    pub(super) fn new(timing: StepTiming) -> SubscriptionSteps {
        SubscriptionSteps {
            work: StoppableWork::default(),
            timing,
        }
    }

    /// How long a copy placement holds its claim before the claim counts as
    /// abandoned.
    pub(super) const fn placement_lease(&self) -> Duration {
        self.timing.placement_lease
    }

    /// End every step where it stands, and wait until none runs. A step is not
    /// waited for, since its context source may answer late or never, and what it
    /// leaves undone is owed.
    pub(super) async fn stop(&self) {
        self.work.stop().await;
    }
}

impl StepRunner for SubscriptionSteps {
    fn run<'runner>(&'runner self, step: BoxFuture<'static, ()>) -> BoxFuture<'runner, ()> {
        Box::pin(async move {
            match self.work.run(step, self.timing.patience).await {
                WaitedWork::Ended => {}
                WaitedWork::Stopped => debug!("a step of a subscription was ended with its tenant; what it left is owed"),
                WaitedWork::Outlasting => debug!("a step of a subscription goes on after its caller was answered"),
                WaitedWork::Panicked(failure) => error!(%failure, "a step of a subscription ended abnormally; what it left is owed"),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::subscription_steps::{StepTiming, SubscriptionSteps};
    use andromeda_configuration::schema::federation::forwarding::ForwardingConfig;
    use andromeda_subscription_forwarding::step_runner::StepRunner;
    use std::{future::pending, time::Duration};
    use tokio::time::timeout;

    /// The lease outlasts a placement that runs until the request deadline cuts
    /// it off, and a client of a peer waiting for this broker is answered before
    /// the peer gives up.
    #[test]
    fn a_claim_outlasts_its_request_and_a_client_is_answered_within_the_forwarding_timeout() {
        let forwarding = ForwardingConfig::default();
        let deadline = Duration::from_secs(30);

        let timing = StepTiming::new(deadline, forwarding.request_timeout());

        assert!(timing.placement_lease > deadline);
        assert!(timing.patience < forwarding.request_timeout());
        assert!(!timing.patience.is_zero());
    }

    /// A source that does not answer holds back neither the request that called
    /// for a step nor the end of the tenant's runtime.
    #[tokio::test]
    async fn a_step_that_hangs_holds_back_neither_its_caller_nor_the_shutdown() {
        let steps = SubscriptionSteps::new(StepTiming::new(Duration::from_secs(30), Duration::from_millis(20)));
        let at_once = Duration::from_secs(10);

        timeout(at_once, steps.run(Box::pin(pending()))).await.expect("the caller is answered");
        timeout(at_once, steps.stop()).await.expect("the step is ended");
    }
}
