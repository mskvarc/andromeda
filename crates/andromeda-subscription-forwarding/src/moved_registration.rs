//! Deleting the copies held at the context source a registration names no more
//! (clauses 5.8.1.4 and 5.9.3).
//!
//! An update that names another endpoint or tenant hands over the registration
//! as it was with the identifiers its copies had. Each copy has another
//! identifier by then and is owed its placement at the source the registration
//! names now, which the source it leaves is not waited for. That one is asked
//! again for what it did not delete as
//! [`LEFT_COPY_RETRY`](crate::update_retry::LEFT_COPY_RETRY) says, by a step of its
//! own that nobody waits for.
//!
//! Its address is not kept, so nobody can ask it after that. But another address
//! is often another name of the same broker, and then the broker the registration
//! names now holds what the one before did not confirm the deletion of. So it is
//! asked for each such copy as for any other it owes the deletion of, by the step
//! and then by the background pass. Only its registration as it stands says
//! whether it is asked at all, whatever the registration offered before. A 404
//! from the source before may come from a proxy that has no route any more, so it
//! ends the attempts there and not the deletion.
//!
//! That goes for a copy under an identifier this broker minted. No other source
//! holds a subscription under one, so a source that never held the copy says so
//! and that ends the deletion. A source can also assign an identifier of its own to
//! a copy (clause 5.2.12), and another source may hold a subscription under the
//! same one, the copy just placed there among them. So the source that assigned it
//! is the only one ever asked about such a copy, which is owed no deletion once the
//! registration names another, and it is forgotten when the attempts are over.

use crate::{
    error::SubscriptionForwardingError,
    left_copies::{CopyHold, LateArrival, LeftCopy},
    registration_removal::LastDeletion,
    service::SubscriptionForwardingService,
    step_runner::{StepRunner, step_of},
    update_retry::LEFT_COPY_RETRY,
    withdrawal_ledger::CopyAbsence,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use futures::{FutureExt, StreamExt, future::join, stream};
use std::{collections::HashSet, future::ready, mem::take, sync::Arc};
use thiserror::Error;
use tracing::warn;

/// What a request to the source a registration named before makes of a copy.
#[derive(Debug)]
enum LeftOutcome {
    /// Nobody is asked about it any more.
    Settled,
    /// The source before is not asked again, and the one the registration names
    /// now is.
    HandedOn(CopyHold),
    /// The source before is asked again.
    Open(LeftCopy),
}

/// What one round of requests to the source a registration named before left.
#[derive(Debug, Default)]
struct LeftRound {
    /// The copies that source is asked about again.
    open: Vec<LeftCopy>,
    /// The copies the source the registration names now is asked about.
    handed_on: Vec<CopyHold>,
}

impl LeftRound {
    /// Whether nobody is to be asked any more.
    const fn is_settled(&self) -> bool {
        self.open.is_empty() && self.handed_on.is_empty()
    }

    /// Whether the source before is to be asked again.
    const fn outcome(&self) -> Result<(), StillHeld> {
        if self.open.is_empty() { Ok(()) } else { Err(StillHeld) }
    }
}

/// Why the source a registration named before is asked again.
#[derive(Debug, Clone, Copy, Error)]
#[error("the source may still hold a copy")]
struct StillHeld;

impl SubscriptionForwardingService {
    /// Place the copies recorded for the source the registration `before` names
    /// now, and have `copies` deleted at the one `before` names. The attempts after
    /// the first go on in a step of their own.
    ///
    /// # Errors
    ///
    /// Propagates the ledgers' failure to read what is due at the other source.
    pub(crate) async fn follow_move(self: Arc<Self>, before: ContextSourceRegistration, copies: Vec<LeftCopy>) -> Result<(), SubscriptionForwardingError> {
        self.forget_unowed_routes(&before.id, &copies).await;
        // The source left may be down, which is no reason to keep the other one
        // waiting.
        let (placed, asked) = join(self.visit_registration(&before.id), self.ask_source_left(&before, copies)).await;
        if !asked.is_settled() {
            let steps = Arc::clone(&self.steps);
            start(steps.as_ref(), async move { self.delete_left(&before, asked).await });
        }
        placed
    }

    /// Have the source `sent` names, which the registration under that identifier
    /// does not lead to, asked about `copy`, which a step sent there, as about any
    /// other copy left at it. All the attempts go on in a step of their own, since the
    /// source may be one that hangs.
    pub(crate) fn ask_about_sent(self: &Arc<Self>, sent: &ContextSourceRegistration, copy: LeftCopy) {
        let service = Arc::clone(self);
        let before = sent.clone(); // clone: the attempts outlive the step that sent the copy
        start(self.steps.as_ref(), async move {
            let copies = vec![copy];
            service.forget_unowed_routes(&before.id, &copies).await;
            let asked = service.ask_source_left(&before, copies).await;
            service.delete_left(&before, asked).await;
        });
    }

    /// Forget the route of each of `copies` that is owed no deletion, before the
    /// source `registration` names now is sent anything: it may assign the same
    /// identifier to the copy it is given, whose route has to stand. One recorded
    /// for another copy meanwhile keeps its route.
    async fn forget_unowed_routes(&self, registration: &Identifier, copies: &[LeftCopy]) {
        let forgotten: Vec<_> = copies
            .iter()
            .filter_map(|copy| match copy {
                LeftCopy::Owed(_) => None,
                LeftCopy::Unowed(remote) => Some(self.forget_route(remote).map(move |outcome| (remote, outcome)).boxed()),
            })
            .collect();
        stream::iter(forgotten)
            .buffer_unordered(self.federation.forwarding_concurrency().get())
            .for_each(|(remote, outcome)| {
                if let Err(error) = outcome {
                    warn!(%remote, %registration, %error, "the route of a subscription copy left at the source before could not be forgotten");
                }
                ready(())
            })
            .await;
    }

    /// Ask the source `before` names for the deletion of each of `copies`,
    /// whatever becomes of the others.
    async fn ask_source_left(&self, before: &ContextSourceRegistration, copies: Vec<LeftCopy>) -> LeftRound {
        let deletions: Vec<_> = copies.into_iter().map(|copy| self.ask_about(before, copy).boxed()).collect();
        let mut outcomes = stream::iter(deletions).buffer_unordered(self.federation.forwarding_concurrency().get());
        let mut round = LeftRound::default();
        while let Some(outcome) = outcomes.next().await {
            match outcome {
                LeftOutcome::Settled => {}
                LeftOutcome::HandedOn(copy) => round.handed_on.push(copy),
                LeftOutcome::Open(copy) => round.open.push(copy),
            }
        }
        round
    }

    /// Ask the source `before` names to delete `copy`, and forget what it deleted.
    async fn ask_about(&self, before: &ContextSourceRegistration, copy: LeftCopy) -> LeftOutcome {
        let answer = self.delete_last(before, copy.remote()).await;
        let copy = match copy {
            LeftCopy::Owed(copy) => copy,
            LeftCopy::Unowed(_) => {
                return match answer {
                    LastDeletion::Confirmed | LastDeletion::Absent | LastDeletion::Unasked => LeftOutcome::Settled,
                    LastDeletion::Open => LeftOutcome::Open(copy),
                };
            }
        };
        let recorded = match answer {
            LastDeletion::Confirmed => self.forget_withdrawn(copy.remote()).await.map(|()| LastDeletion::Confirmed),
            LastDeletion::Absent => match copy.arrival() {
                LateArrival::Possible => Ok(LastDeletion::Open),
                LateArrival::AsRecorded => self.withdrawals.await_arrival(copy.remote()).await.map(|absence| match absence {
                    CopyAbsence::Final => LastDeletion::Absent,
                    CopyAbsence::Open => LastDeletion::Open,
                }),
            },
            other @ (LastDeletion::Unasked | LastDeletion::Open) => Ok(other),
        };
        match recorded {
            Ok(LastDeletion::Confirmed) => LeftOutcome::Settled,
            Ok(LastDeletion::Absent | LastDeletion::Unasked) => LeftOutcome::HandedOn(copy),
            Ok(LastDeletion::Open) => LeftOutcome::Open(LeftCopy::Owed(copy)),
            Err(error) => {
                warn!(remote = %copy.remote(), registration = %before.id, %error, "what the source a registration named before answered of a subscription copy could not be recorded");
                LeftOutcome::Open(LeftCopy::Owed(copy))
            }
        }
    }

    /// Ask the source `before` names again for the copies the round `asked` left
    /// open, until none is or [`LEFT_COPY_RETRY`] is spent, and ask the source the
    /// registration names now for what the one before did not confirm.
    async fn delete_left(&self, before: &ContextSourceRegistration, mut asked: LeftRound) {
        let mut run = LEFT_COPY_RETRY.start(self.left_copy_delay.as_ref());
        // The round that left these is the first attempt of the run.
        self.hand_on(&before.id, take(&mut asked.handed_on)).await;
        while run.settle(asked.outcome(), |_, _| true).await.is_continue() {
            let open = self.still_open(&before.id, asked.open).await;
            asked = self.ask_source_left(before, open).await;
            self.hand_on(&before.id, take(&mut asked.handed_on)).await;
        }
        let mut handed_on = Vec::new();
        for copy in asked.open {
            match copy {
                LeftCopy::Owed(copy) => {
                    warn!(remote = %copy.remote(), registration = %before.id, "the source a registration named before did not delete a subscription copy; the one it names now is asked to");
                    handed_on.push(copy);
                }
                LeftCopy::Unowed(remote) => {
                    warn!(%remote, registration = %before.id, "the source a registration named before did not delete a subscription copy it had assigned an identifier; it is forgotten");
                }
            }
        }
        self.hand_on(&before.id, handed_on).await;
    }

    /// Let go of `copies`, which the source `registration` named before is not
    /// asked about any more, and ask the source it names now for the deletion of
    /// each that is still owed one and that no other run holds. What that leaves
    /// open is owed as any other deletion there.
    async fn hand_on(&self, registration: &Identifier, copies: Vec<CopyHold>) {
        if copies.is_empty() {
            return;
        }
        let owed = self.owed_at(registration).await;
        let handed: Vec<ForwardedCopy> = copies
            .into_iter()
            .map(CopyHold::let_go)
            .filter(|remote| owed.as_ref().is_none_or(|owed| owed.contains(remote)) && !self.left_copies.is_held(remote))
            .map(|remote| ForwardedCopy {
                registration: registration.clone(), // clone: a copy owns the registration it names
                remote_subscription: remote,
            })
            .collect();
        self.delete_at_sources(&handed).await;
    }

    /// The ones of `copies` that are still to be asked about. The deletion of one
    /// that is owed at `registration` may have been settled by another run or by
    /// the removal of the registration.
    async fn still_open(&self, registration: &Identifier, copies: Vec<LeftCopy>) -> Vec<LeftCopy> {
        let Some(owed) = self.owed_at(registration).await else {
            return copies;
        };
        copies
            .into_iter()
            .filter(|copy| match copy {
                LeftCopy::Owed(copy) => owed.contains(copy.remote()),
                LeftCopy::Unowed(_) => true,
            })
            .collect()
    }

    /// The copies owed their deletion at `registration`, `None` when they can't be
    /// read. Asking about one that was settled does no harm, and nobody can ask the
    /// source before once its attempts are given up.
    async fn owed_at(&self, registration: &Identifier) -> Option<HashSet<Identifier>> {
        match self.withdrawals.owed_at(registration).await {
            Ok(owed) => Some(owed.into_iter().collect()),
            Err(error) => {
                warn!(%registration, %error, "the deletions owed at a registration could not be read; every copy left is asked about");
                None
            }
        }
    }
}

/// Start `attempts` as a step nobody waits for: whoever called for them would wait
/// for the source as well.
fn start(steps: &dyn StepRunner, attempts: impl Future<Output = ()> + Send + 'static) {
    let step = step_of(attempts.map(Ok));
    let _started = steps.run(step).now_or_never();
}
