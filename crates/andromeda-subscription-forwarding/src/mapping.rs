//! The identifier mappings clause 5.8.1.4 has the broker keep.
//!
//! Two of them are tenant-scoped: a local subscription to its companion context
//! source registration subscription, and a local subscription to the copy
//! forwarded to each registration. The third is platform-wide: every
//! subscription identifier this broker mints and hands to a peer (a companion
//! or a forwarded copy) to the tenant it belongs to, so an inbound
//! notification, which carries no tenant of ours (clause 6.3.14), can still be
//! routed to the right tenant.

use crate::{
    copy_members::CopyMember,
    error::SubscriptionForwardingError,
    forwarded_claim::{ForwardedClaim, OpenClaim, PlacementRecord, SettledPlacement},
    redirect_ledger::{CopyStanding, DebtKey},
};
use andromeda_http_headers::via::Via;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use andromeda_tenancy::tenant_ref::TenantRef;
use chrono::{DateTime, Utc};
use enumset::EnumSet;
use futures::future::BoxFuture;
use std::time::Duration;

/// The companion of a local subscription as its records stand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanionState {
    /// The companion, `None` when none is linked.
    pub id: Option<Identifier>,
    /// The `Via` chain the local subscription came here with (Table 6.3.18-2),
    /// `None` when it came through no context source. No source it names is given
    /// a copy, since that would send the subscription back where it came from,
    /// and every copy is sent with it.
    pub came_through: Option<Via>,
    /// Since when it is known that the sources the subscription came through
    /// were not recorded, `None` when they were.
    pub origin_unknown_since: Option<DateTime<Utc>>,
    /// The update the companion is owed, or its creation.
    pub debt: Option<DebtKey>,
}

/// One copy of a local subscription as its record stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedCopy {
    /// The identifier the copy carries at its source.
    pub remote: Identifier,
    /// The members its source may hold.
    pub held: EnumSet<CopyMember>,
    /// The update the copy is owed, if any.
    pub debt: Option<DebtKey>,
    /// The placement no answer of the source has settled, if one is open.
    pub claim: Option<OpenClaim>,
    /// Since when the source has refused the claimed copy for a reason that can
    /// pass, `None` while it has not.
    pub refused_since: Option<DateTime<Utc>>,
}

impl RecordedCopy {
    /// Whether the source may hold this copy under `identifier`, as the recorded one
    /// or as the one claimed to take its place.
    #[must_use]
    pub fn is_named(&self, identifier: &Identifier) -> bool {
        self.remote == *identifier
            || match &self.claim {
                Some(OpenClaim::Replacement(replacement)) => replacement == identifier,
                Some(OpenClaim::Recorded) | None => false,
            }
    }
}

/// The copy a notification arrived under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifyingCopy {
    /// The local subscription the copy reduces.
    pub local: Identifier,
    /// The registration whose source holds the copy and sent the notification.
    pub sender: Identifier,
    /// How the copy is recorded.
    pub record: NotifyingRecord,
}

/// How the copy a notification arrived under is recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyingRecord {
    /// Its source accepted it.
    Settled,
    /// It is claimed, as the first copy at the registration or to take the place
    /// of the one recorded there, and no answer of the source has settled the
    /// claim.
    Claimed,
}

/// What the updates of a registration since this broker records them wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationWrite {
    /// A member that decides on its copies.
    Reconsidered,
    /// Nothing but members that don't, such as a later `expiresAt`.
    Renewed,
}

/// The tenant-scoped mappings of the distributed subscription side.
///
/// A store removes a subscription's mappings together with the subscription,
/// and a registration's forwarded copies together with the registration.
pub trait SubscriptionForwardingStore: Send + Sync + 'static {
    /// Record that `companion` is the context source registration subscription
    /// mirroring `local`, in place of the one it had, and owe the copies it calls
    /// for their placement. Answers that debt, `None` when `local` owed one
    /// already, which stands. Fails with
    /// [`SubscriptionError::NotFound`](andromeda_subscription::error::SubscriptionError::NotFound)
    /// when `local` does not exist.
    fn link_companion<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        companion: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<DebtKey>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;

    /// What is recorded of the companion of `local`, `None` when `local` does
    /// not exist.
    fn companion_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<CompanionState>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// The local subscription whose companion is `companion`, if any.
    fn local_of_companion<'life0, 'life1, 'async_trait>(
        &'life0 self,
        companion: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<Identifier>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Every copy of `local`, one claimed to take the place of another beside
    /// it.
    fn forwarded_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Vec<ForwardedCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// The copy of `local` at `registration`, if one is recorded.
    fn copy_at<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<RecordedCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;

    /// What the updates of `registration` wrote.
    fn last_write_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        registration: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<RegistrationWrite, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// The copy a notification under `remote_subscription` comes from, if this
    /// broker placed one under that identifier, or claimed one there that takes
    /// the place of another.
    fn notifying_copy<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote_subscription: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<NotifyingCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Whether the copy a source holds under `remote_subscription` holds its
    /// local subscription as it stands, `None` when no such copy is recorded any
    /// more. Read after the subscription, it says so of the state that was read.
    fn standing_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote_subscription: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<CopyStanding>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Record `remote` as the copy of `local` at `registration` before it is
    /// sent there, under a lease of `lease` from now.
    ///
    /// The claim waits for an update of `local` or of the registration that is
    /// being committed, and one that starts later finds the copy recorded. So a
    /// copy written from what is read after the claim is up to date, or is owed
    /// an update. Nothing is recorded when a copy is recorded there already, or
    /// when either `local` or the registration does not exist.
    fn claim_forwarded<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        remote: &'life3 Identifier,
        lease: Duration,
    ) -> BoxFuture<'async_trait, Result<ForwardedClaim, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait;

    /// Claim the placement of `replacement`, which takes the place of the copy
    /// of `local` recorded at `registration` and is written from the state
    /// `debt` stands for, under a lease of `lease` from now. Nothing is recorded
    /// when no copy is recorded there or a placement is open there already.
    fn claim_replacement<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        replacement: &'life3 Identifier,
        debt: DebtKey,
        lease: Duration,
    ) -> BoxFuture<'async_trait, Result<ForwardedClaim, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait;

    /// Settle the placement of `local` at `registration` its source accepted.
    ///
    /// In one change of the record the copy goes under the identifier its
    /// source assigned, its claim ends, the debt it settles is cleared, and the
    /// copy it replaces, if any, is owed its withdrawal.
    fn settle_forwarded<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        settled: &'life3 SettledPlacement,
    ) -> BoxFuture<'async_trait, Result<PlacementRecord, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait;
}

/// The platform-wide route from a minted subscription identifier to its tenant.
pub trait ForwardedSubscriptionRouter: Send + Sync + 'static {
    /// Record that `minted` belongs to `tenant`.
    fn register<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        minted: &'life1 Identifier,
        tenant: &'life2 TenantRef,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;

    /// The tenant `minted` belongs to, if this broker minted it.
    fn tenant_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        minted: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<TenantRef>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Forget `minted`.
    fn unregister<'life0, 'life1, 'async_trait>(&'life0 self, minted: &'life1 Identifier) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;
}
