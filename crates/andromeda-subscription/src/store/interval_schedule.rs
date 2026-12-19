//! The port a periodic sweep learns which `timeInterval` subscriptions are due
//! through, and records the grid points one answered without a notification
//! (clause 5.8.6).

use crate::{error::SubscriptionError, stored_subscription::StoredSubscription};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;

/// When the periodic (`timeInterval`) subscriptions are due.
pub trait IntervalSchedule: Send + Sync + 'static {
    /// Find active interval-based subscriptions due at or before an explicit
    /// execution cutoff.
    ///
    /// The cutoff is the drain pass's own instant rather than the wall clock, so
    /// the set found matches the pass the drain was scheduled for.
    fn find_due_interval_subscriptions<'life0, 'life1, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        cutoff: DateTime<Utc>,
    ) -> BoxFuture<'async_trait, Result<Vec<StoredSubscription>, SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;
    /// The earliest instant strictly after `cutoff` at which some active
    /// interval subscription is next due, or `None` when the family has none.
    ///
    /// The interval drain sleeps until this instant instead of polling, so an
    /// idle tenant issues no periodic-notification query between due times.
    fn next_interval_due<'life0, 'life1, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        cutoff: DateTime<Utc>,
    ) -> BoxFuture<'async_trait, Result<Option<DateTime<Utc>>, SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;
    /// Record `cutoff` as the sweep instant one active interval subscription
    /// answered its grid at without a notification: it matched nothing, so it
    /// is not re-read before its next grid point and its `lastNotification`
    /// stays the instant of the last notification actually sent (Table
    /// 5.2.14.2-1).
    fn record_interval_tick<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        id: &'life2 Identifier,
        cutoff: DateTime<Utc>,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
}
