//! A subscription store that records every outcome write it is asked for, and
//! holds the writes of one subscription until a test releases them, so a test
//! can tell which outcomes one write carried.

use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::{
    error::SubscriptionError,
    notification_slot::{NotificationSlot, NotificationSlotGate, OutcomeRecord},
    outcome_tally::OutcomeTally,
    store::notification_accounting::NotificationAccounting,
};
use async_trait::async_trait;
use std::sync::Mutex;
use tokio::sync::{Notify, Semaphore};

/// Whether the store answers its writes as written or as failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WriteAnswer {
    /// Every outcome write is recorded and answered as written, and every
    /// slot is free to claim.
    Written,
    /// Every outcome write is recorded and answered as a saturated store, and
    /// so is every slot claim.
    Saturated,
}

/// The store, answering every write as its [`WriteAnswer`] says.
pub(crate) struct OutcomeRecordingStore {
    /// The writes asked for, in the order they started.
    writes: Mutex<Vec<(Identifier, OutcomeTally)>>,
    /// The subscription whose writes wait for [`OutcomeRecordingStore::release`].
    held: Option<Identifier>,
    /// One permit per held write let through.
    released: Semaphore,
    /// Signalled when a held write starts waiting.
    held_write_started: Notify,
    /// How every write is answered.
    answer: WriteAnswer,
}

impl OutcomeRecordingStore {
    /// A store whose writes for `held` wait to be released, and every write
    /// answered with `answer`.
    pub(crate) fn new(held: Option<Identifier>, answer: WriteAnswer) -> OutcomeRecordingStore {
        OutcomeRecordingStore {
            writes: Mutex::new(Vec::new()),
            held,
            released: Semaphore::new(0),
            held_write_started: Notify::new(),
            answer,
        }
    }

    /// The writes asked for so far.
    pub(crate) fn writes(&self) -> Vec<(Identifier, OutcomeTally)> {
        self.writes.lock().expect("the write record is never poisoned").clone()
    }

    /// Wait until a held write has started.
    pub(crate) async fn held_write_started(&self) {
        self.held_write_started.notified().await;
    }

    /// Let `writes` held writes through.
    pub(crate) fn release(&self, writes: usize) {
        self.released.add_permits(writes);
    }
}

#[async_trait]
impl NotificationAccounting for OutcomeRecordingStore {
    async fn claim_notification_slot(
        &self,
        _target: &ContextTarget,
        _id: &Identifier,
        _gate: NotificationSlotGate,
    ) -> Result<NotificationSlot, SubscriptionError> {
        match self.answer {
            WriteAnswer::Written => Ok(NotificationSlot::Claimed(OutcomeRecord::OutcomeOnly)),
            WriteAnswer::Saturated => Err(SubscriptionError::StoreSaturated),
        }
    }

    async fn record_outcomes(&self, _target: &ContextTarget, id: &Identifier, tally: OutcomeTally) -> Result<(), SubscriptionError> {
        self.writes.lock().expect("the write record is never poisoned").push((id.clone(), tally));
        if self.held.as_ref() == Some(id) {
            self.held_write_started.notify_one();
            self.released.acquire().await.expect("the semaphore is never closed").forget();
        }
        match self.answer {
            WriteAnswer::Written => Ok(()),
            WriteAnswer::Saturated => Err(SubscriptionError::StoreSaturated),
        }
    }
}
