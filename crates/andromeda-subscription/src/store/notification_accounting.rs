//! The port each notification writes its bookkeeping back to its subscription
//! through: the slot it claims before it is sent, and the outcome it records
//! after.

use crate::{
    error::SubscriptionError,
    notification_slot::{NotificationSlot, NotificationSlotGate},
    outcome_tally::OutcomeTally,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use futures::future::BoxFuture;

/// The lifecycle bookkeeping the notification path writes back to a
/// subscription.
pub trait NotificationAccounting: Send + Sync + 'static {
    /// Atomically claim a notification slot of an active subscription, gated
    /// on the ceilings the policy layer computed from the subscription's
    /// `throttling` and its endpoint's `cooldown`: each ceiling that is present
    /// narrows the claim to a state row whose corresponding instant is null or
    /// at or before it.
    ///
    /// A gate stamping at the claim moves `timesSent` and `lastNotification`
    /// with it and answers [`OutcomeRecord::OutcomeOnly`](crate::notification_slot::OutcomeRecord::OutcomeOnly); any other gate
    /// moves nothing and answers [`OutcomeRecord::CountingNotification`](crate::notification_slot::OutcomeRecord::CountingNotification) with
    /// the claim's instant, so the outcome counts the notification.
    fn claim_notification_slot<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        id: &'life2 Identifier,
        gate: NotificationSlotGate,
    ) -> BoxFuture<'async_trait, Result<NotificationSlot, SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
    /// Record the outcomes `tally` adds up on the subscription in one write,
    /// whatever the subscription's status is by then.
    fn record_outcomes<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        id: &'life2 Identifier,
        tally: OutcomeTally,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
}
