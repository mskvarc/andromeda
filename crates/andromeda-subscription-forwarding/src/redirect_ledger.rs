//! Which companions and copies are owed an update (clauses 5.8.1.4 and
//! 5.8.2.4), with the instant it is next due.
//!
//! A copy holds the local subscription reduced to its registration and written
//! under the settings of the deployment ([`PlacementTerms`]), so it falls
//! behind when any of the three changes. The debt is written with the change:
//! the transaction that updates a subscription owes an update to its companion
//! and to each of its copies, and the one that updates a registration owes one
//! to each copy held at its source. A copy whose placement is still claimed is
//! owed one like any other, since what its source holds of it was written before
//! the change.
//!
//! The adoption of other terms concerns every companion or copy of the tenant,
//! so it writes no debt. The background pass goes through them in one order and
//! owes them the adopted terms a page at a time, and the ledger holds how far it
//! has come. A copy it has not come to is behind like one that is owed an
//! update.
//!
//! A debt names the change it stands for by its [`DebtKey`], and a later change
//! puts a new key in its place. The key is read before the subscription and the
//! registration an update is written from, and the source's acceptance of that
//! update clears the debt only while it still carries that key. So whatever cuts
//! an update off, and whichever change overtakes it, the debt stands until the
//! source has taken a state at least as late as the change.
//!
//! The debts and the terms outlive the process, so a broker that stops in the
//! middle of a backlog goes on with the rest, and adopting the same terms again
//! owes nothing anew.

use crate::{copy_members::CopyMember, error::SubscriptionForwardingError, placement_terms::PlacementTerms};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use derive_more::{From, Into};
use enumset::EnumSet;
use futures::future::BoxFuture;

/// Names the change one debt stands for. No two debts share a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, From, Into)]
pub struct DebtKey(i64);

/// What of a local subscription is owed an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedirectTarget {
    /// Its companion context source registration subscription.
    Companion,
    /// Its copy at this registration's context source.
    CopyAt(Identifier),
}

/// Whether a copy holds the subscription as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyStanding {
    /// Nothing the copy is written from has changed since its source took it, or
    /// since it was sent there.
    UpToDate,
    /// The copy is owed an update, or is still to be owed the adopted terms, so
    /// its source may decide by an earlier state of the subscription.
    Outdated,
}

/// Whether a companion or copy an attempt was put off for was owed anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwedTarget {
    /// It was, and is due again later.
    Something,
    /// It was owed nothing. It may have been withdrawn or settled meanwhile.
    Nothing,
}

/// The ledger of the companions and copies owed an update.
pub trait RedirectLedger: Send + Sync + 'static {
    /// Adopt `terms` as the ones this tenant's companions and copies are placed
    /// under.
    ///
    /// Another receiver than the one adopted last, or a first adoption, puts
    /// every companion and every copy behind. Another default of
    /// `splitEntities` alone does so to the copies of the subscriptions that
    /// leave the member out. The adoption costs the same however many there are.
    /// Adopting the terms adopted last changes nothing.
    fn adopt_terms<'life0, 'life1, 'async_trait>(
        &'life0 self,
        terms: &'life1 PlacementTerms,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Owe the adopted receiver to up to `limit` further companions placed before
    /// its adoption, due from now, and answer how many were owed it: none once
    /// every one was.
    fn owe_adopted_receiver<'life0, 'async_trait>(&'life0 self, limit: u32) -> BoxFuture<'async_trait, Result<u64, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;

    /// Go through up to `limit` further copies placed before the adoption of the
    /// terms, owing an update due from now to each the terms concern, and answer
    /// how many were gone through: none once every one was.
    fn owe_adopted_terms<'life0, 'async_trait>(&'life0 self, limit: u32) -> BoxFuture<'async_trait, Result<u64, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;

    /// Up to `limit` local subscriptions whose companion's update, or creation,
    /// has fallen due, the longest overdue first.
    fn overdue_companions<'life0, 'async_trait>(&'life0 self, limit: u32) -> BoxFuture<'async_trait, Result<Vec<Identifier>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;

    /// Record that the companion of `local` took the update `debt` owed it. A
    /// later debt stands.
    fn companion_updated<'life0, 'life1, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        debt: DebtKey,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Record that the source of the copy of `local` at `registration` may hold
    /// `members` and no others: before an update is sent, what it holds already
    /// and what the update gives it.
    fn record_held<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        members: EnumSet<CopyMember>,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;

    /// Record that the source of the copy of `local` at `registration` took the
    /// update `debt` owed it and holds `members`. A later debt stands.
    fn copy_updated<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        debt: DebtKey,
        members: EnumSet<CopyMember>,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;

    /// Make the update `target` of `local` is owed, and the claim of its
    /// placement, due again as
    /// [`UPDATE_RETRY`](crate::update_retry::UPDATE_RETRY) spaces the attempts.
    /// A target that owes nothing is left as it is, and the answer says so.
    fn postpone<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        target: &'life2 RedirectTarget,
    ) -> BoxFuture<'async_trait, Result<OwedTarget, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;

    /// Do as [`RedirectLedger::postpone`] for the copy claimed for `local` at
    /// `registration`, whose source refused it for a reason that can pass, and
    /// record since when it has, unless it did before.
    fn postpone_refused<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<OwedTarget, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;

    /// Leave the update `debt` owes the copy of `local` at `registration`
    /// standing without an instant it is due at, since nothing the registration
    /// advertises brings the copy up to date. A change of the subscription or of
    /// the registration writes another debt, which this leaves alone.
    fn suspend<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        debt: DebtKey,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
}
