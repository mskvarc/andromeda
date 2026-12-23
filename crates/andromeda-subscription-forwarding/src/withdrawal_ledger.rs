//! The copies withdrawn from their context sources that a source has not
//! confirmed the deletion of.
//!
//! A copy leaves the mappings the moment it is withdrawn: its subscription was
//! deleted, expired or stopped matching, or another copy took its place. Its
//! source may not be reached then, and it goes on holding the copy and
//! notifying under it. So the copy is owed its deletion in the transaction that
//! takes it from the mappings, and the debt stands until the source has deleted
//! it or answered that it holds none. A notification under a withdrawn copy is
//! refused as one under an identifier this broker does not know.
//!
//! A source that offers the deletion and refuses the method takes none until its
//! registration changes. What it holds stays recorded without an instant its
//! deletion is due at, so nothing wakes the tenant for it and the source is
//! given no further copy in place of one.

use crate::error::SubscriptionForwardingError;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use futures::future::BoxFuture;

/// Whether a context source has failed to delete a copy it still holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceDeletions {
    /// No deletion the source was sent is outstanding.
    Confirmed,
    /// The source did not delete a copy it was asked to, or takes no deletion.
    Outstanding,
}

/// The ledger of the copies owed their deletion.
pub trait WithdrawalLedger: Send + Sync + 'static {
    /// Take the copy of `local` at `registration` from the mappings, and the
    /// one claimed to replace it, and owe each its deletion, answering those.
    fn withdraw_copy<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<Vec<ForwardedCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;

    /// Take every copy of `local` from the mappings as
    /// [`WithdrawalLedger::withdraw_copy`] takes one.
    fn withdraw_every_copy<'life0, 'life1, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Vec<ForwardedCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// End the claim of `claimed` at `registration`, which its source refused,
    /// and owe that copy its deletion. A copy it would have replaced stays
    /// recorded, and a copy that was only claimed is forgotten. Answers `None`,
    /// with nothing changed, when the claim was settled meanwhile.
    fn withdraw_claimed<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        claimed: &'life3 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<ForwardedCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait;

    /// Owe `copy`, which nothing records, its deletion.
    fn owe_withdrawal<'life0, 'life1, 'async_trait>(
        &'life0 self,
        copy: &'life1 ForwardedCopy,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Record that the source holds nothing under `remote`.
    fn withdrawn<'life0, 'life1, 'async_trait>(&'life0 self, remote: &'life1 Identifier) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Make the deletion `remote` is owed due again as
    /// [`UPDATE_RETRY`](crate::update_retry::UPDATE_RETRY) spaces the attempts.
    fn postpone_withdrawal<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Leave the deletion `remote` is owed standing without an instant it is due
    /// at, since its source takes none. A change of the registration makes it due
    /// again.
    fn suspend_withdrawal<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Up to `limit` copies whose deletion has fallen due, taking the
    /// registrations in turn as
    /// [`RedirectLedger::overdue_copies`](crate::redirect_ledger::RedirectLedger::overdue_copies)
    /// does.
    fn overdue_withdrawals<'life0, 'async_trait>(&'life0 self, limit: u32) -> BoxFuture<'async_trait, Result<Vec<ForwardedCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;

    /// Whether the source of `registration` failed to delete a copy it holds.
    fn deletions_at<'life0, 'life1, 'async_trait>(
        &'life0 self,
        registration: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<SourceDeletions, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;
}
