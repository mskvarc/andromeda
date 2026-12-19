//! The port stored subscriptions are read back through: one by its
//! identifier, or the active set a matched event is delivered against.

use crate::{error::SubscriptionError, stored_subscription::StoredSubscription};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use futures::future::BoxFuture;

/// Reading stored subscriptions back.
pub trait SubscriptionLookup: Send + Sync + 'static {
    /// Retrieve a subscription by identifier, with the key it is stored under.
    fn get<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        id: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<StoredSubscription>, SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
    /// List all subscriptions with active status, each with the key it is
    /// stored under, because these are the ones a matched event enqueues a
    /// delivery against.
    fn list_active<'life0, 'life1, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
    ) -> BoxFuture<'async_trait, Result<Vec<StoredSubscription>, SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;
}
