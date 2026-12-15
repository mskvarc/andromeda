//! Batch entity operations (clauses 5.6.7 to 5.6.10).
//!
//! Every one of them is N independent single-entity writes: the specification
//! returns per-entity results and explicitly permits partial success, so a
//! failure for one entity never rolls back another. Large batches are cut into
//! chunks so preparation and writing can overlap, and each chunk becomes one
//! commit whose statements the store fuses as it sees fit.
//!
//! An array is allowed to name the same entity more than once, and clause
//! 5.5.11 requires those instances to behave as if they had arrived in separate
//! requests, in array order. That ordering is imposed before any chunking, by
//! splitting the array into the successive rounds of
//! [`SameIdRounds`](crate::batch::same_id_rounds::SameIdRounds): a round holds
//! at most one instance per identifier, rounds run one after another, and only
//! the entries of a single round are chunked and committed concurrently. An
//! array without repeats is one round, so the ordinary batch is unaffected.
//!
//! Each operation reads the clock once, before its first round, and every
//! chunk of every round commits at that instant: "All Entities and Attributes
//! in the batch will get the same modifiedAt timestamp" (clause 5.5.11.0), the
//! instances of one repeated identifier included. An entity another write
//! changed while the batch ran, to a later instant than the batch's, is
//! written after that write instead, as a separate request would write it.

/// The entities of a batch write the admission let through.
pub mod admitted_batch;
/// Committing one chunk and settling what each entity in it did.
mod chunk;
/// Committing one chunk as a read-modify-write of each entity in it.
mod chunk_read_modify_write;
/// The terms every chunk of one batch commits under.
mod chunk_terms;
/// Compare-and-set tests for the batch read-modify-writes.
#[cfg(test)]
mod compare_and_set;
/// Preparing a batch whose entities name different contexts.
mod context_groups;
/// Batch entity creation.
mod create;
/// Batch entity deletion.
mod delete;
/// Compare-and-set tests for the batch deletion, on both of its reads.
#[cfg(test)]
mod deletion_compare_and_set;
/// What a batch deletion reads of each entity.
mod deletion_read;
/// Tests that a batch deletion reads the state it removes only for a
/// subscription that may be owed it.
#[cfg(test)]
mod deletion_reads;
/// Durable-match recording tests for the batch operations.
#[cfg(test)]
mod durable_match_recording;
/// How much of a batch runs where.
pub mod execution;
/// History-recording tests for the batch operations.
#[cfg(test)]
mod history_recording;
/// Batch merge-patch.
mod merge;
/// Tests that a batch write reaching an entity another writer stamped later is
/// written after that write.
#[cfg(test)]
mod predated_writes;
/// Expanding and screening the entities of a batch that name one context.
mod prepare;
/// The whole state a write stores for one entity, across its attempts.
mod requested_state;
/// Ordering the instances an array repeats (clause 5.5.11).
mod same_id_rounds;
/// Tests that an entity whose fragment or replacement modifies nothing stores
/// no write.
#[cfg(test)]
mod unchanged_fragments;
/// Batch attribute update.
mod update;
/// Batch upsert, in both of its modes.
mod upsert;

use crate::{EntityService, batch::admitted_batch::AdmittedBatchEntity, error::EntityError};
use andromeda_ngsi_ld_expansion::written_member::WrittenMember;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;

/// What a batch entity holds under an attribute name, as the batch moves it
/// between the tasks that prepare it: the members of an entity, or the
/// members of a merge fragment (clause 5.6.20).
pub trait BatchMember: WrittenMember + Send + Sync + 'static {}

impl<M: WrittenMember + Send + Sync + 'static> BatchMember for M {}

/// How an upsert treats attributes already held by an existing entity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpsertPolicy {
    /// Merge submitted attributes into the existing entity.
    Update,
    /// Replace the existing entity representation.
    Replace,
}

/// Domain-level result of a batch operation.
///
/// Contains the IDs of successfully processed entities and the per-entity
/// errors for those that failed. Converted to HTTP-layer
/// [`BatchOperationResult`](andromeda_ngsi_ld_problem_details::batch_operation::BatchOperationResult)
/// at the handler boundary.
///
/// One submitted instance contributes exactly one entry, so an identifier the
/// array repeats appears once per instance, clause 5.5.11.0 has each instance
/// answered as if it had arrived in its own request.
pub struct BatchResult {
    /// Entity IDs that were successfully processed.
    pub success: Vec<Identifier>,
    /// Per-entity errors: `(entity_id, domain_error)` pairs.
    pub errors: Vec<(Identifier, EntityError)>,
}

impl BatchResult {
    /// An outcome that has processed nothing yet.
    const fn empty() -> BatchResult {
        BatchResult {
            success: Vec::new(),
            errors: Vec::new(),
        }
    }
}

impl EntityService {
    /// Whether a batch of `len` entities is cut into chunks of the configured size.
    const fn is_large_batch(&self, len: usize) -> bool {
        len >= self.batch_execution.large_threshold
    }

    /// Entities per chunk for a batch of `len`: the configured chunk size for a
    /// large batch, the whole batch otherwise, and never zero.
    fn batch_chunk_len(&self, len: usize) -> usize {
        if self.is_large_batch(len) {
            self.batch_execution.chunk_size.min(len).max(1)
        } else {
            len.max(1)
        }
    }

    /// The chunks one round is committed in, in round order.
    ///
    /// Committing these concurrently is safe exactly because they come from a
    /// round: a round holds each identifier at most once, so no two chunks can
    /// carry two instances of the same entity and land them out of array order
    /// (clause 5.5.11.0).
    fn round_chunks(&self, round: Vec<AdmittedBatchEntity>) -> Vec<Vec<AdmittedBatchEntity>> {
        let chunk_len = self.batch_chunk_len(round.len());
        let mut entries = round.into_iter();
        let mut chunks = Vec::new();
        loop {
            let chunk: Vec<AdmittedBatchEntity> = entries.by_ref().take(chunk_len).collect();
            if chunk.is_empty() {
                return chunks;
            }
            chunks.push(chunk);
        }
    }
}

/// Fold every chunk's result into `batch`, failing on the first chunk-level
/// error. A per-entity failure is carried in `errors` and does not fail here.
fn collect_chunks(batch: &mut BatchResult, chunk_results: Vec<Result<BatchResult, EntityError>>) -> Result<(), EntityError> {
    for result in chunk_results {
        let chunk_result = result?;
        batch.success.extend(chunk_result.success);
        batch.errors.extend(chunk_result.errors);
    }
    Ok(())
}
