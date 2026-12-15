//! Batch upsert (clause 5.6.8), in both of its modes.
//!
//! Both modes are read-modify-writes of each entity (see
//! [`crate::batch::chunk_read_modify_write`]): a write against an entity read
//! holds only while the entity is unchanged since the read, and an insert of an
//! entity read as absent holds only while it still is. An entity created
//! concurrently is therefore updated or replaced by the next attempt, as clause
//! 5.6.8.4 does for an Entity that exists, rather than answered as processed
//! with its content dropped.
//!
//! Replace mode overwrites the entity's current state wholesale, so any
//! attribute the replacement omits is deleted and needs a tombstone. That diff
//! is only meaningful against the state the entity actually had when the write
//! landed, which is what the compare-and-set guarantees. The diff is taken
//! against the stored current state rather than the temporal catalogue on
//! purpose: catalogue rows outlive the attributes they describe, because a
//! deletion writes a tombstone rather than dropping the row, so diffing against
//! them would re-tombstone already-deleted attributes on every upsert.
//!
//! Update mode merges instead of replacing, so only explicit null-sentinel
//! removals imply tombstones. Clause 5.6.8.4 is what puts them there: its
//! update mode runs "the behaviour defined by clause 5.6.2 [...] limited to a
//! local operation", and clause 5.6.2.4 is one of the three clauses that say
//! "NGSI-LD Nulls should be supported by this operation".
//!
//! Neither mode sees an identifier twice: clause 5.5.11.2 requires the
//! instances an array repeats to be replaced or updated "in chronological
//! order", so the coordinator hands each one to a separate round, and a chunk
//! carries at most one instance of any entity.

use crate::{
    EntityService,
    batch::{
        BatchResult,
        UpsertPolicy,
        admitted_batch::{AdmittedBatch, AdmittedBatchEntity},
        chunk_terms::ChunkTerms,
        same_id_rounds::SameIdRounds,
    },
    error::EntityError,
    side_effect::SideEffectPlacement,
    write_kind::BatchUpsert,
};
use andromeda_context_commit::registration_fence::RegistrationFence;
use andromeda_fan_out::bounded::fan_out_ordered;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::system_instant::SystemInstant};
use andromeda_telemetry::entity::{self, EntityOperation};
use chrono::Utc;
use futures::StreamExt;

/// Replace mode.
mod replace;
/// Update mode.
mod update;

/// One chunk's per-entity upsert results.
type UpsertOutcome = (BatchResult, Vec<Identifier>);

/// One chunk's per-entity upsert results, the failures it collected while
/// preparing them, and the identifiers it created.
type UpsertChunkOutcome = (BatchResult, Vec<(Identifier, EntityError)>, Vec<Identifier>);

impl EntityService {
    /// Create or update the admitted entities in a single batch operation
    /// (NGSI-LD 5.6.8), in the mode they were admitted for.
    ///
    /// The batch writes the branch `placement` names and runs its side effects
    /// where `placement` puts them, and commits only while the registrations
    /// stand as `fence` says its forwarding chose them (clause 4.3.6.3).
    ///
    /// An identifier the array repeats is created by its first instance and
    /// replaced or updated by each later one, in array order, so the stored
    /// entity is the one clause 5.5.11.2 asks for: the result of merging all of
    /// the instances in order. Every instance is a write of its own, which is
    /// what puts all of them into the Temporal Evolution of Entities.
    ///
    /// # Errors
    ///
    /// Reports the first chunk-level failure: [`EntityError::Persistence`]
    /// when the store could not read or commit a chunk. A failure that concerns
    /// one entity only is carried in [`BatchResult::errors`] instead, because
    /// clause 5.6.8 reports batch results per entity, among them an entity
    /// the forwarding phase narrowed whose remainder does not expand, and
    /// [`EntityError::Contention`] for an entity whose write lost to a
    /// concurrent writer on every attempt.
    pub async fn batch_upsert(
        &self,
        placement: SideEffectPlacement<'_>,
        admitted: AdmittedBatch<BatchUpsert>,
        fence: RegistrationFence,
    ) -> Result<(BatchResult, Vec<Identifier>), EntityError> {
        let terms = ChunkTerms { placement, fence };
        let timer = entity::start(EntityOperation::BatchUpsert);
        let result: Result<(BatchResult, Vec<Identifier>), EntityError> = async {
            let now = SystemInstant::new(Utc::now());
            let (BatchUpsert(policy), entities) = admitted.into_parts();
            let rounds = SameIdRounds::from_entries(entities, AdmittedBatchEntity::id);
            let mut batch = BatchResult::empty();
            let mut created = Vec::new();

            for round in rounds.into_rounds() {
                let chunk_results: Vec<Result<UpsertChunkOutcome, EntityError>> =
                    fan_out_ordered(self.round_chunks(round), self.batch_execution.chunk_write_concurrency, |chunk| async move {
                        let mut chunk_errors = Vec::new();
                        let outcome = match policy {
                            UpsertPolicy::Update => self.batch_upsert_update_chunk(terms, chunk, &mut chunk_errors, now).await,
                            UpsertPolicy::Replace => self.batch_upsert_replace_chunk(terms, chunk, &mut chunk_errors, now).await,
                        };
                        outcome.map(|(result, chunk_created)| (result, chunk_errors, chunk_created))
                    })
                    .collect()
                    .await;

                for result in chunk_results {
                    let (chunk_result, chunk_errors, mut chunk_created) = result?;
                    batch.success.extend(chunk_result.success);
                    batch.errors.extend(chunk_errors);
                    batch.errors.extend(chunk_result.errors);
                    created.append(&mut chunk_created);
                }
            }

            Ok((batch, created))
        }
        .await;
        timer.finish_result(&result);
        result
    }
}
