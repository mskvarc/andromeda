//! The port a Snapshot's preparation is claimed, leased, staged and published
//! through.
//!
//! A preparation claim's lease is handed over as a span, never as an instant:
//! the store compares every lease with its own clock, so it counts the span
//! from that clock, and a worker whose clock differs from the store's never
//! holds a lease that has already lapsed.

use crate::{error::SnapshotError, store::SnapshotPreparationJob};
use andromeda_context_commit::lease_holder::LeaseHolder;
use andromeda_context_space::snapshot_target::SnapshotTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::snapshot::{ExecutionResultDetails, SnapshotStatus};
use futures::future::BoxFuture;
use std::time::Duration;

/// Claiming preparing Snapshots and carrying each claimed preparation out of
/// `preparing`.
pub trait PreparationJobs: Send + Sync + 'static {
    /// Resolve the private context branch populated during query capture.
    fn staging_target<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<SnapshotTarget>, SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Claim the next snapshot awaiting bounded preparation, if one exists,
    /// leasing it for `lease` from the claim.
    fn next_preparing<'life0, 'async_trait>(
        &'life0 self,
        claimed_by: LeaseHolder,
        lease: Duration,
    ) -> BoxFuture<'async_trait, Result<Option<SnapshotPreparationJob>, SnapshotError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;

    /// Claim the preparation of the Snapshot `id` just created for `lease`
    /// from the claim, if no worker holds it and, for a clone, its source has
    /// left `preparing`.
    ///
    /// Unlike [`PreparationJobs::next_preparing`], which passes over a row
    /// another transaction holds, this waits out a brief hold such as a read
    /// recording the Snapshot's last use, so the creation's own pass is not
    /// turned away by the client polling the Snapshot it just created.
    fn claim_created<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
        claimed_by: LeaseHolder,
        lease: Duration,
    ) -> BoxFuture<'async_trait, Result<Option<SnapshotPreparationJob>, SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Renew a preparation lease for `lease` from the renewal if it is still
    /// held by `claimed_by`.
    fn renew_preparation_lease<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
        claimed_by: LeaseHolder,
        lease: Duration,
    ) -> BoxFuture<'async_trait, Result<bool, SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Restart a preparation still claimed by `claimed_by` from an empty
    /// staging branch, extending its lease to `lease` from the restart; false
    /// when the claim was lost or the Snapshot is no longer preparing.
    ///
    /// A re-attempted capture writes every result again, so whatever an earlier
    /// attempt staged is discarded first.
    fn restart_preparation<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
        claimed_by: LeaseHolder,
        lease: Duration,
    ) -> BoxFuture<'async_trait, Result<bool, SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Give up a preparation claim held by `claimed_by`, leaving the Snapshot
    /// preparing and immediately claimable by any worker rather than only once
    /// the lease has run out.
    fn release_preparation<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
        claimed_by: LeaseHolder,
    ) -> BoxFuture<'async_trait, Result<(), SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Advance a snapshot out of `preparing`, recording the execution details.
    ///
    /// The transition itself is validated by the policy layer; this is
    /// unconditional apart from the guard on the stored status still being
    /// `preparing`, which is what makes a concurrent second executor a no-op.
    /// A `failure` publishes an empty branch, so the failed Snapshot stays
    /// addressable.
    fn update_status<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
        claimed_by: LeaseHolder,
        status: SnapshotStatus,
        queries_details: Option<&'life2 [ExecutionResultDetails]>,
        temporal_queries_details: Option<&'life3 [ExecutionResultDetails]>,
    ) -> BoxFuture<'async_trait, Result<u64, SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait;

    /// Atomically publish staged current and temporal rows and leave preparation.
    fn promote_capture<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
        claimed_by: LeaseHolder,
        status: SnapshotStatus,
        queries_details: Option<&'life2 [ExecutionResultDetails]>,
        temporal_queries_details: Option<&'life3 [ExecutionResultDetails]>,
    ) -> BoxFuture<'async_trait, Result<(), SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait;

    /// Copy a source branch into a claimed preparing clone, then publish it.
    ///
    /// The copy reads the whole source as of one moment, in its own
    /// transaction, without blocking writers on the source or status reads of
    /// the clone; the publication is a second, short transaction. A failure
    /// between the two leaves only staged rows, which the next restart or claim
    /// of the clone discards.
    fn promote_clone<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        source_id: &'life1 Identifier,
        target_id: &'life2 Identifier,
        claimed_by: LeaseHolder,
    ) -> BoxFuture<'async_trait, Result<(), SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
}
