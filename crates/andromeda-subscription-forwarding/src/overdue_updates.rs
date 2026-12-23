//! The background pass of a tenant over what its subscriptions still owe their
//! context sources.
//!
//! A step that brings a subscription's copies up to date can end early: a source
//! does not answer, a read fails, the tenant is unloaded or the process stops.
//! What it leaves is a companion or copy owed an update, a claim no answer
//! settled, or a copy owed its deletion, each with the instant it falls due. The
//! deployment's settings owe updates as well: clause 5.8.1.4 sets the
//! notification endpoint of a copy "to that of the local Broker", and one placed
//! under another receiver has every notification it sends refused, while the
//! default of `splitEntities` decides whether the copy of a subscription that
//! leaves the member out carries its filters. The tenant adopts the settings it
//! runs under before it serves a request, which makes what was placed under
//! others owe an update.
//!
//! A pass takes at most [`OVERDUE_PAGE`] of each kind, so a tenant with many
//! copies reaches its sources at that pace after a change. The companions go
//! first, which reaches no source: a copy a companion calls for is claimed, and
//! is due with the others.
//!
//! The sources are then reached beside each other and what one source is owed
//! one after the other, for at most [`SOURCE_TIME`] each. A source that does not
//! answer so holds up neither the others nor the end of the pass, and what it is
//! still owed stays due for the next one.

use crate::{distribution_step::Distribution, error::SubscriptionForwardingError, redirect_ledger::RedirectTarget, service::SubscriptionForwardingService};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use futures::{FutureExt, StreamExt, future::BoxFuture, stream};
use indexmap::IndexMap;
use std::time::{Duration, Instant};
use tracing::{debug, warn};

/// The companions, and separately the abandoned claims, the owed copies and the
/// owed deletions, one pass takes at most. The passes that follow work through a
/// longer backlog.
const OVERDUE_PAGE: u32 = 100;

/// How long one source is sent what it is owed in one pass before the rest is
/// left to the next. It is taken before each request and not during one, so a
/// source is always reached once.
const SOURCE_TIME: Duration = Duration::from_secs(5);

/// The lease of a copy claimed in a pass: it is due at once, since the same pass
/// sends what is due after it has claimed.
const DUE_AT_ONCE: Duration = Duration::ZERO;

/// Group `owed` by the registration `at` names of each, in the order each
/// registration first comes.
fn by_registration<T, O>(owed: Vec<T>, at: impl Fn(T) -> (Identifier, O)) -> IndexMap<Identifier, Vec<O>> {
    let mut sources: IndexMap<Identifier, Vec<O>> = IndexMap::new();
    for one in owed {
        let (registration, rest) = at(one);
        sources.entry(registration).or_default().push(rest);
    }
    sources
}

/// Run `settle` for everything each source of `sources` is owed, at most
/// `at_once` sources beside each other, and what one is owed one after the other
/// for at most `source_time`.
async fn reach_each<'s, O: Send>(
    sources: IndexMap<Identifier, Vec<O>>,
    at_once: usize,
    source_time: Duration,
    settle: impl Fn(Identifier, O) -> BoxFuture<'s, ()> + Sync,
) {
    let settle = &settle;
    stream::iter(sources)
        .for_each_concurrent(at_once, |(registration, owed)| async move {
            let began = Instant::now();
            for one in owed {
                if began.elapsed() >= source_time {
                    debug!(%registration, "a context source used up its time in a pass; the rest stays due");
                    break;
                }
                settle(registration.clone(), one).await; // clone: each settlement owns the registration it is for
            }
        })
        .await;
}

impl SubscriptionForwardingService {
    /// Bring up to date every companion and copy that has fallen due, and
    /// delete every withdrawn copy whose deletion has, up to [`OVERDUE_PAGE`] of
    /// each kind.
    ///
    /// One that fails is logged and made due again as
    /// [`UPDATE_RETRY`](crate::update_retry::UPDATE_RETRY) spaces the attempts,
    /// and the pass goes on with the others.
    ///
    /// # Errors
    ///
    /// Propagates the ledgers' failure to read what is due.
    pub async fn settle_overdue(&self) -> Result<(), SubscriptionForwardingError> {
        let mut withdrawn = Vec::new();
        for local in self.redirects.overdue_companions(OVERDUE_PAGE).await? {
            match self.distribute(&local, DUE_AT_ONCE).boxed().await {
                Ok(Distribution::Withdrawn(copies)) => withdrawn.extend(copies),
                Ok(Distribution::Mirrored { .. } | Distribution::Gone) => {}
                Err(error) => self.postpone_owed(&local, &RedirectTarget::Companion, &error).await,
            }
        }
        let copies = by_registration(self.redirects.overdue_copies(OVERDUE_PAGE).await?, |owed| (owed.registration, owed.local));
        let at_once = self.federation.forwarding_concurrency().get();
        reach_each(copies, at_once, SOURCE_TIME, |registration, local| {
            self.settle_copy(registration, local).boxed()
        })
        .await;
        withdrawn.extend(self.withdrawals.overdue_withdrawals(OVERDUE_PAGE).await?);
        let withdrawn = by_registration(withdrawn, |copy| (copy.registration, copy.remote_subscription));
        reach_each(withdrawn, at_once, SOURCE_TIME, |registration, remote| {
            self.settle_withdrawal(registration, remote).boxed()
        })
        .await;
        Ok(())
    }

    /// Bring the copy of `local` at `registration` up to date, or make it due
    /// again later.
    async fn settle_copy(&self, registration: Identifier, local: Identifier) {
        if let Err(error) = self.settle_owed_copy(&local, &registration).await {
            self.postpone_owed(&local, &RedirectTarget::CopyAt(registration), &error).await;
        }
    }

    /// Bring the copy of `local` at `registration` up to date by the rule its
    /// companion gives, the companion being brought up to date first when it is
    /// behind.
    async fn settle_owed_copy(&self, local: &Identifier, registration: &Identifier) -> Result<(), SubscriptionForwardingError> {
        let rule = match self.standing_rule(local).await? {
            Some(rule) => rule,
            None => match self.distribute(local, DUE_AT_ONCE).boxed().await? {
                Distribution::Mirrored { rule, .. } => rule,
                Distribution::Withdrawn(_) | Distribution::Gone => return Ok(()),
            },
        };
        self.bring_copy(local, registration, &rule).boxed().await
    }

    /// Delete the withdrawn copy `remote` at the source of `registration`, or
    /// make its deletion due again later.
    async fn settle_withdrawal(&self, registration: Identifier, remote: Identifier) {
        let copy = ForwardedCopy {
            registration,
            remote_subscription: remote,
        };
        if let Err(error) = self.delete_owed(&copy).await {
            warn!(registration = %copy.registration, remote = %copy.remote_subscription, %error, "a withdrawn subscription copy could not be deleted");
            if let Err(error) = self.withdrawals.postpone_withdrawal(&copy.remote_subscription).await {
                warn!(registration = %copy.registration, remote = %copy.remote_subscription, %error, "an owed deletion could not be postponed");
            }
        }
    }

    /// Make `target` of `local` due again later, after `error` kept it from being
    /// brought up to date.
    async fn postpone_owed(&self, local: &Identifier, target: &RedirectTarget, error: &SubscriptionForwardingError) {
        warn!(subscription = %local, ?target, %error, "a companion or copy owed an update could not be brought up to date");
        if let Err(error) = self.redirects.postpone(local, target).await {
            warn!(subscription = %local, ?target, %error, "an owed update could not be postponed");
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{overdue_updates::reach_each, reassembly_harness::identifier};
    use futures::FutureExt;
    use indexmap::IndexMap;
    use std::{sync::Mutex, time::Duration};
    use tokio::time::sleep;

    /// The source that answers nothing in time.
    const HANGING: &str = "urn:ngsi-ld:ContextSourceRegistration:hanging";

    /// How long the hanging source takes for each request.
    const HANGS_FOR: Duration = Duration::from_millis(60);

    /// A pass would otherwise wait out one timeout after the other for all that a
    /// source that does not answer is owed.
    #[tokio::test]
    async fn a_source_that_does_not_answer_is_left_once_it_used_up_its_time() {
        let answering = "urn:ngsi-ld:ContextSourceRegistration:answering";
        let sources = IndexMap::from([
            (identifier(HANGING), (0..100).collect::<Vec<u32>>()),
            (identifier(answering), (0..100).collect()),
        ]);
        let reached = Mutex::new(Vec::new());

        reach_each(sources, 2, HANGS_FOR * 2, |registration, _| {
            let reached = &reached;
            async move {
                if registration == identifier(HANGING) {
                    sleep(HANGS_FOR).await;
                }
                reached.lock().expect("the log is never poisoned").push(registration);
            }
            .boxed()
        })
        .await;

        let reached = reached.into_inner().expect("the log is never poisoned");
        let hung = reached.iter().filter(|registration| **registration == identifier(HANGING)).count();
        pretty_assertions::assert_eq!(hung, 2);
        pretty_assertions::assert_eq!(reached.len() - hung, 100, "the other source is sent all it is owed");
    }
}
