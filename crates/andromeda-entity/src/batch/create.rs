//! Batch entity creation (clause 5.6.7).
//!
//! Each entity is created as Create Entity creates it (clause 5.6.7.4), with
//! nothing read first: a create holds only while the entity does not exist,
//! so a concurrent create answers 409 for that entity alone. An identifier
//! whose identity row holds no current state (a Temporal Evolution, or a
//! deletion whose history is still queued) is created anew on that row
//! (clause 5.6.1), and the store refuses the creation when the row holds
//! an instant later than the batch's, a deletion's that committed while the
//! batch ran: the instances would be recorded before the tombstones that end
//! their predecessors. Such an entity is created again after that instant.

use crate::{
    EntityService,
    batch::{
        BatchResult,
        admitted_batch::{AdmittedBatch, AdmittedBatchEntity, prepared_chunk},
        chunk_read_modify_write::{ChunkRewrite, PlannedWrite, Unread},
        chunk_terms::ChunkTerms,
        collect_chunks,
        requested_state::{RequestedState, built},
    },
    error::EntityError,
    side_effect::SideEffectPlacement,
    write_kind::BatchCreate,
};
use andromeda_context_commit::registration_fence::RegistrationFence;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_fan_out::bounded::fan_out_ordered;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::system_instant::SystemInstant};
use andromeda_telemetry::entity::{self, EntityOperation};
use chrono::Utc;
use futures::StreamExt;
use std::collections::HashSet;

/// Creating each entity of a chunk (clause 5.6.7.4 runs the behaviour of
/// clause 5.6.1 per entity).
struct CreateRewrite<'a> {
    /// The service whose insert builds each write.
    service: &'a EntityService,
    /// The branch the chunk writes.
    target: &'a ContextTarget,
}

impl ChunkRewrite for CreateRewrite<'_> {
    type Entry = RequestedState;

    type Read = Unread;

    fn id(entry: &RequestedState) -> &Identifier {
        entry.id()
    }

    fn build(&self, entry: RequestedState, _read: Option<Unread>, now: SystemInstant) -> Result<PlannedWrite<RequestedState>, Box<(Identifier, EntityError)>> {
        let (id, state) = entry.into_state()?;
        built(self.service.chunk_insert(self.target, id, state, now)?)
    }
}

impl EntityService {
    /// Create the admitted entities in a single batch operation (NGSI-LD 5.6.7).
    ///
    /// The batch writes the branch `placement` names and runs its side effects
    /// where `placement` puts them, and commits only while the registrations
    /// stand as `fence` says its forwarding chose them (clause 4.3.6.3).
    ///
    /// # Errors
    ///
    /// Reports the first chunk-level failure: [`EntityError::Persistence`]
    /// when the store could not commit a chunk. A
    /// failure that concerns one entity only is carried in
    /// [`BatchResult::errors`] instead, because clause 5.6.7 reports batch
    /// results per entity.
    pub async fn batch_create(
        &self,
        placement: SideEffectPlacement<'_>,
        admitted: AdmittedBatch<BatchCreate>,
        fence: RegistrationFence,
    ) -> Result<BatchResult, EntityError> {
        let terms = ChunkTerms { placement, fence };
        let timer = entity::start(EntityOperation::BatchCreate);
        let result: Result<BatchResult, EntityError> = async {
            let now = SystemInstant::new(Utc::now());
            let (_, entities) = admitted.into_parts();
            // Clause 5.5.11.1: only the first instance of an identifier creates, so
            // there is nothing left to order and no second round to run.
            let (deduped, errors) = Self::dedupe_create_entities(entities);
            let mut batch = BatchResult { success: Vec::new(), errors };
            if deduped.is_empty() {
                return Ok(batch);
            }

            let chunk_results: Vec<Result<BatchResult, EntityError>> =
                fan_out_ordered(self.round_chunks(deduped), self.batch_execution.chunk_write_concurrency, |chunk| async move {
                    self.batch_create_chunk(terms, chunk, now).await
                })
                .collect()
                .await;
            collect_chunks(&mut batch, chunk_results)?;

            Ok(batch)
        }
        .await;
        timer.finish_result(&result);
        result
    }

    /// Reject the second and later appearances of a repeated identifier.
    ///
    /// A batch that names one entity twice is asking to create it twice, and
    /// the second is a conflict exactly as it would be in a separate request
    /// (NGSI-LD 6.4.3.1).
    fn dedupe_create_entities(entities: Vec<AdmittedBatchEntity>) -> (Vec<AdmittedBatchEntity>, Vec<(Identifier, EntityError)>) {
        let first_instances = {
            let mut seen = HashSet::with_capacity(entities.len());
            entities.iter().map(|entity| seen.insert(entity.id())).collect::<Vec<_>>()
        };
        let mut deduped = Vec::with_capacity(entities.len());
        let mut errors = Vec::new();
        for (entity, first) in entities.into_iter().zip(first_instances) {
            if first {
                deduped.push(entity);
            } else {
                errors.push((entity.id().clone(), EntityError::already_exists(entity.id()))); // clone: error result owns the entity ID
            }
        }

        (deduped, errors)
    }

    /// Create the entities of one chunk at `now`, answering an identifier the chunk
    /// repeats with a conflict. Fails only on a store failure that concerns the whole chunk.
    async fn batch_create_chunk(&self, terms: ChunkTerms<'_>, chunk: Vec<AdmittedBatchEntity>, now: SystemInstant) -> Result<BatchResult, EntityError> {
        // Clause 5.6.7.4 runs the behaviour of Create Entity for each item, and
        // clause 5.5.4 excepts only the fragments of a partial update or a
        // merge from its NGSI-LD Null prohibitions.
        let mut errors = Vec::new();
        let mut seen: HashSet<Identifier> = HashSet::with_capacity(chunk.len());
        let mut entries = Vec::with_capacity(chunk.len());
        for entity in prepared_chunk(chunk) {
            // clone: the set remembers the identifier the entity moves on with
            if seen.insert(entity.id.clone()) {
                entries.push(RequestedState::Requested(Box::new(entity)));
            } else {
                errors.push((entity.id.clone(), EntityError::already_exists(&entity.id))); // clone: error result owns the entity ID
            }
        }

        let rewrite = CreateRewrite {
            service: self,
            target: terms.target(),
        };
        let outcome = self.commit_chunk_read_modify_write(terms, &rewrite, entries, now).await?;
        errors.extend(outcome.errors);

        Ok(BatchResult {
            success: outcome.success,
            errors,
        })
    }
}
