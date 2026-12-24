//! The port the subscription lifecycle keeps the subscription resources
//! through: listing them, creating, updating and deleting one, and expiring
//! the ones past their `expiresAt`.

use crate::{creation_origin::CreationOrigin, error::SubscriptionError, notifying_since::NotifyingRestart, store::SubscriptionFields};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_http_headers::via::Via;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::subscription::{Subscription, SubscriptionStatus};
use andromeda_ngsi_ld_query::page_window::PageWindow;
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;

/// Keeping the subscription resources clients create, update and delete.
pub trait SubscriptionRecords: Send + Sync + 'static {
    /// List the page `window` selects of the subscriptions of this kind, in
    /// identifier order, with the total number of them (clause 6.3.13).
    ///
    /// The collection is ordered by the subscription identifier in either
    /// pagination mode: it is unique, so an offset page is deterministic and a
    /// cursor (clause 5.5.9.1) has a single key to continue from. The page is
    /// returned ascending; a store that reads a backward or from-end page
    /// descending reverses it first.
    fn list<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        window: &'life2 PageWindow,
    ) -> BoxFuture<'async_trait, Result<(Vec<Subscription>, i64), SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
    /// Delete a subscription by identifier. Returns rows affected.
    ///
    /// Every copy of it recorded at a context source is owed its deletion there
    /// in the same transaction (clause 5.8.5.4).
    fn delete<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        id: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<u64, SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
    /// Check whether a subscription with the given identifier exists.
    fn exists<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        id: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<bool, SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
    /// Expire subscriptions at or before an explicit execution cutoff and return their identifiers.
    ///
    /// The companion of each is owed an update in the same transaction, which
    /// withdraws what the subscription left at the context sources.
    fn expire_due<'life0, 'life1, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        cutoff: DateTime<Utc>,
    ) -> BoxFuture<'async_trait, Result<Vec<Identifier>, SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;
    /// Create a new subscription with the given fields and status, both
    /// instants of its [`NotifyingSince`](crate::notifying_since::NotifyingSince)
    /// the creating transaction's timestamp.
    ///
    /// What it is created for is recorded in the same transaction (clause
    /// 5.8.1.4): the `Via` chain of its creating request (Table 6.3.18-2), with
    /// the companion it is owed unless it is `localOnly`, or its link to the
    /// local subscription it mirrors.
    fn create_subscription<'life0, 'life1, 'life2, 'life3, 'life4, 'life5, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        id: &'life2 Identifier,
        fields: &'life3 SubscriptionFields<'life4>,
        status: SubscriptionStatus,
        origin: CreationOrigin<'life5>,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        'life4: 'async_trait,
        'life5: 'async_trait,
        Self: 'async_trait;
    /// Update an existing subscription, restarting at the update's transaction
    /// timestamp each instant `restart` names. Returns rows affected.
    ///
    /// Its companion and every copy of it recorded at a context source are owed
    /// the update in the same transaction (clause 5.8.2.4). The `Via` chain of
    /// the updating request takes the place of the stored one when it names every
    /// hop of that and more.
    fn update_subscription<'life0, 'life1, 'life2, 'life3, 'life4, 'life5, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        id: &'life2 Identifier,
        fields: &'life3 SubscriptionFields<'life4>,
        status: SubscriptionStatus,
        restart: NotifyingRestart,
        incoming_via: Option<&'life5 Via>,
    ) -> BoxFuture<'async_trait, Result<u64, SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        'life4: 'async_trait,
        'life5: 'async_trait,
        Self: 'async_trait;
}
