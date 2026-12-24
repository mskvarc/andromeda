//! What the context sources of a tenant are owed, source by source.
//!
//! The background pass goes from one registration to the next and reads what is
//! due at its source alone. So the backlog of one source, however long, neither
//! hides what the others are owed nor makes it dearer to find.

use crate::error::SubscriptionForwardingError;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use futures::future::BoxFuture;

/// One thing that has fallen due at a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DueWork {
    /// The copy of this local subscription is to be sent or updated.
    Copy(Identifier),
    /// The withdrawn copy under this identifier is to be deleted.
    Deletion(Identifier),
}

/// What has fallen due at a tenant's context sources, found by the registration
/// that names each.
pub trait SourceWorklist: Send + Sync + 'static {
    /// The first registration after `after`, in the order of identifiers, whose
    /// source something is due at.
    fn next_source<'life0, 'life1, 'async_trait>(
        &'life0 self,
        after: Option<&'life1 Identifier>,
    ) -> BoxFuture<'async_trait, Result<Option<Identifier>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// What has fallen due at the source of `registration`: the claims, then the
    /// updates, then the deletions, up to `limit` of each and the longest overdue
    /// first. A copy that is claimed and owed an update is named once.
    fn due_at<'life0, 'life1, 'async_trait>(
        &'life0 self,
        registration: &'life1 Identifier,
        limit: u32,
    ) -> BoxFuture<'async_trait, Result<Vec<DueWork>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;
}
