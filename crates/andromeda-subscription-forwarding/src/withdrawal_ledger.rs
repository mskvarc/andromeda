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
//! A copy can be withdrawn while the request that places it is still on its way.
//! The source answers a deletion that overtakes it that it holds none, and stores
//! the copy afterwards. So that answer ends nothing before the lease the copy was
//! claimed under has run out, which is longer than a request can take.
//!
//! A deletion is owed at the registration the copy was placed through. When that
//! names another source, the debt stays, and what the source before does not
//! confirm is asked of the one it names now, which may be the same broker under
//! another name. That holds for the identifiers this broker minted alone. One the
//! source before assigned can name a subscription of the other one's own, so no
//! deletion is owed for it from the change on.
//!
//! What a source fails to delete says that it may be given no further copy. A
//! deletion that only waits, for a copy to arrive or for another source to be
//! asked, says nothing of it and is not counted.
//!
//! A source that offers the deletion and refuses the method takes none until its
//! registration changes. What it holds stays recorded without an instant its
//! deletion is due at, so nothing wakes the tenant for it and the source is
//! given no further copy in place of one.

use crate::error::SubscriptionForwardingError;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use futures::future::BoxFuture;
use std::time::Duration;

/// Whether a request may still bring a withdrawn copy to its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyArrival {
    /// None is on its way.
    Settled,
    /// One may be, for this long.
    OpenFor(Duration),
}

/// Whether a withdrawn copy is done with, though its source did not delete it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyAbsence {
    /// Its source holds none and will not, or can be asked no more.
    Final,
    /// Its source may still come to hold it, or is still to be asked for the last
    /// time, so the deletion stays owed.
    Open,
}

/// Whether a context source has failed to delete a copy it still holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceDeletions {
    /// No deletion the source was sent is outstanding.
    Confirmed,
    /// The source did not delete a copy it was asked to, or takes no deletion.
    Outstanding,
}

/// Whether a copy is still owed its deletion at its registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WithdrawalStanding {
    /// It is.
    Owed,
    /// It was deleted or forgotten, or its registration names a source that knows
    /// nothing of its identifier.
    Settled,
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

    /// Owe `copy`, which nothing records, its deletion. `arrival` says whether it
    /// may still be on its way. A copy that is owed it already is taken to be on its
    /// way until the later of the two instants.
    fn owe_withdrawal<'life0, 'life1, 'async_trait>(
        &'life0 self,
        copy: &'life1 ForwardedCopy,
        arrival: CopyArrival,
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

    /// Put off the deletion `remote` is owed, whose source answered that it holds
    /// none, until no request can bring the copy there any more, and answer whether
    /// one still may. The source failed nothing, so no attempt is counted.
    fn await_arrival<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<CopyAbsence, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Forget the deletion `remote` is owed, whose registration is not found, once
    /// the row of that is gone, and answer [`CopyAbsence::Open`] while it stands. A
    /// registration that has expired is asked through for the last time by the
    /// sweep that removes it.
    fn forget_orphan<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<CopyAbsence, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// The copies owed their deletion at `registration`, whether or not it is due.
    fn owed_at<'life0, 'life1, 'async_trait>(
        &'life0 self,
        registration: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Vec<Identifier>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Whether `copy` is still owed its deletion at its registration.
    fn standing_of_withdrawal<'life0, 'life1, 'async_trait>(
        &'life0 self,
        copy: &'life1 ForwardedCopy,
    ) -> BoxFuture<'async_trait, Result<WithdrawalStanding, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Put off the deletion `remote` is owed, which nobody was asked for, without
    /// counting an attempt.
    fn defer_withdrawal<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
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
