//! Batch merge-patch.
//!
//! Like batch update, a read-modify-write over the whole chunk; unlike it, the
//! fragment is applied with the Merge Entity semantics of clause 5.6.17
//! (behaviour in clause 5.5.12) rather than appended (clause 5.6.3).
//!
//! A chunk carries at most one instance of any entity, because the coordinator
//! gives each instance of a repeated identifier a round of its own. That is
//! what makes the stored entity "the entity resulting from merging all of the
//! entity instances, in the correct order" and puts every instance into the
//! Temporal Evolution of Entities (clause 5.5.11.5).

use crate::{
    EntityService,
    batch::{
        BatchResult,
        admitted_batch::{AdmittedBatch, AdmittedBatchEntity, prepared_chunk},
        chunk::UpdatedStates,
        chunk_read_modify_write::{ChunkRewrite, PlannedWrite},
        chunk_terms::ChunkTerms,
        collect_chunks,
        prepare::PreparedEntity,
        same_id_rounds::SameIdRounds,
    },
    entity_snapshot::EntitySnapshot,
    error::EntityError,
    side_effect::SideEffectPlacement,
    write_kind::BatchMerge,
};
use andromeda_context_commit::registration_fence::RegistrationFence;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_fan_out::bounded::fan_out_ordered;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::system_instant::SystemInstant};
use andromeda_telemetry::entity::{self, EntityOperation};
use chrono::Utc;
use futures::StreamExt;

/// Merging each entity of a chunk into the entity as an attempt read it
/// (clause 5.6.20.4 runs the merge of clause 5.6.17 per entity).
struct MergeRewrite<'a> {
    /// The service whose merge builds each write.
    service: &'a EntityService,
    /// The branch the chunk writes.
    target: &'a ContextTarget,
}

impl ChunkRewrite for MergeRewrite<'_> {
    type Entry = PreparedEntity;

    type Read = EntitySnapshot;

    fn id(entry: &PreparedEntity) -> &Identifier {
        &entry.id
    }

    fn build(
        &self,
        entry: PreparedEntity,
        snapshot: Option<EntitySnapshot>,
        now: SystemInstant,
    ) -> Result<PlannedWrite<PreparedEntity>, Box<(Identifier, EntityError)>> {
        let Some(snapshot) = snapshot else {
            let error = EntityError::not_found(&entry.id);
            return Err(Box::new((entry.id, error)));
        };
        let mut merged = EntityState::clone(&snapshot.state);
        if let Err(error) = merged.merge(&entry.document, None) {
            return Err(Box::new((entry.id, EntityError::from(error))));
        }
        let write = self.service.chunk_update(
            self.target,
            entry.id.clone(), // clone: the entry is kept to rebuild the write if the store refuses it
            UpdatedStates {
                previous: &snapshot,
                current: merged,
            },
            now,
        )?;
        Ok(PlannedWrite { entry, write })
    }
}

impl EntityService {
    /// Merge the admitted partial updates into their entities in a single batch
    /// operation.
    ///
    /// The batch writes the branch `placement` names and runs its side effects
    /// where `placement` puts them, and commits only while the registrations
    /// stand as `fence` says its forwarding chose them (clause 4.3.6.3).
    ///
    /// An identifier the array repeats is merged once per instance, in array
    /// order, each merge applied to what the previous one produced: clause
    /// 5.5.11.5 keeps only "the entity resulting from merging all of the entity
    /// instances, in the correct order" as the current state, and requires every
    /// instance to reach the Temporal Evolution of Entities.
    ///
    /// # Errors
    ///
    /// Reports the first chunk-level failure: [`EntityError::Persistence`]
    /// when the store could not read or commit a
    /// chunk. A failure that concerns one entity only is carried in
    /// [`BatchResult::errors`] instead.
    pub async fn batch_merge(
        &self,
        placement: SideEffectPlacement<'_>,
        admitted: AdmittedBatch<BatchMerge>,
        fence: RegistrationFence,
    ) -> Result<BatchResult, EntityError> {
        let terms = ChunkTerms { placement, fence };
        let timer = entity::start(EntityOperation::BatchMerge);
        let result: Result<BatchResult, EntityError> = async {
            let now = SystemInstant::new(Utc::now());
            let (_, entities) = admitted.into_parts();
            let rounds = SameIdRounds::from_entries(entities, AdmittedBatchEntity::id);
            let mut batch = BatchResult::empty();
            for round in rounds.into_rounds() {
                let chunk_results: Vec<Result<BatchResult, EntityError>> =
                    fan_out_ordered(self.round_chunks(round), self.batch_execution.chunk_write_concurrency, |chunk| async move {
                        self.batch_merge_chunk(terms, chunk, now).await
                    })
                    .collect()
                    .await;
                collect_chunks(&mut batch, chunk_results)?;
            }
            Ok(batch)
        }
        .await;
        timer.finish_result(&result);
        result
    }

    /// Merge each fragment of `chunk` into its entity at `now`. Fails only on a
    /// store failure that concerns the whole chunk.
    async fn batch_merge_chunk(&self, terms: ChunkTerms<'_>, chunk: Vec<AdmittedBatchEntity>, now: SystemInstant) -> Result<BatchResult, EntityError> {
        // Clause 5.6.20 is the batch form of Merge Entity, whose fragments carry
        // the NGSI-LD Null to arbitrary depth (clause 5.5.12).
        let prepared = prepared_chunk(chunk);
        let mut errors = Vec::new();
        let rewrite = MergeRewrite {
            service: self,
            target: terms.target(),
        };
        let outcome = self.commit_chunk_read_modify_write(terms, &rewrite, prepared, now).await?;
        errors.extend(outcome.errors);
        Ok(BatchResult {
            success: outcome.success,
            errors,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        admission_fixture::admitted_batch,
        batch::BatchResult,
        building_subscription_fixture::BUILDING_TYPE_IRI,
        compare_and_set_fixture::{ContendedService, Watchers, building_id, contended_service, request_building, term, tombstoned_terms},
        side_effect::SideEffectPlacement,
        write_kind::BatchMerge,
    };
    use andromeda_context_commit::registration_fence::RegistrationFence;
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use pretty_assertions::assert_eq;
    use sonic_rs::{Object, Value, json};

    /// The named dataset the stored `speed` holds beside its default instance.
    const DATASET_A: &str = "urn:ngsi-ld:Dataset:A";

    /// One expanded Property instance holding `value`, in `dataset` when named.
    fn property_instance(value: i64, dataset: Option<&str>) -> Value {
        let mut instance = json!({
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": value}]
        });
        if let Some(dataset) = dataset {
            instance["https://uri.etsi.org/ngsi-ld/datasetId"] = json!([{"@id": dataset}]);
        }
        instance
    }

    /// A service whose store holds the Building `a`, whose `speed` holds a
    /// default instance and a [`DATASET_A`] instance, beside a `brand`.
    fn seeded(contended: &ContendedService) -> Identifier {
        let id = building_id("a");
        let mut node = Object::new();
        node.insert("@id", json!(id.as_str()));
        node.insert("@type", json!([BUILDING_TYPE_IRI]));
        node.insert(&term("speed"), json!([property_instance(1, None), property_instance(2, Some(DATASET_A))]));
        node.insert(&term("brand"), json!([property_instance(3, None)]));
        let payload = sonic_rs::to_vec(&json!([node])).expect("JSON");
        contended
            .store
            .seed(&id, EntityState::from_slice(&payload).expect("the fixture is a stored entity"));
        id
    }

    /// Merge the Building `id` carrying `speed` in one batch, inline.
    async fn batch_merge_speed(contended: &ContendedService, id: &Identifier, speed: &Value) -> BatchResult {
        let entities = vec![request_building(id, &json!({"speed": speed}))];
        let admitted = admitted_batch(&contended.service, BatchMerge, entities, &ContextSpec::core_only()).await;
        contended
            .service
            .batch_merge(SideEffectPlacement::Inline(&ContextTarget::Live), admitted, RegistrationFence::Unfenced)
            .await
            .expect("the batch completes")
    }

    /// The `datasetId` of every instance the stored `speed` holds, `None` for
    /// the default instance, or nothing when the attribute is gone.
    fn stored_speed_datasets(contended: &ContendedService, id: &Identifier) -> Vec<Option<String>> {
        let (state, _) = contended.store.stored(id).expect("the Building is stored");
        state
            .attributes()
            .get(term("speed"))
            .map_or_default(|held| held.iter().map(|(dataset, _)| dataset.map(ToString::to_string)).collect())
    }

    /// Clause 5.6.20.4 runs the Merge Entity of clause 5.6.17, and clause
    /// 5.5.12 removes "the target member" a fragment sets to the NGSI-LD Null:
    /// every instance goes, the named one with the default one.
    #[tokio::test]
    async fn a_batch_merge_removes_every_instance_of_a_member_set_to_the_null() {
        let contended = contended_service(Watchers::None).await;
        let id = seeded(&contended);

        let result = batch_merge_speed(&contended, &id, &json!("urn:ngsi-ld:null")).await;

        assert_eq!(result.success, vec![id.clone()]);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(
            stored_speed_datasets(&contended, &id),
            Vec::<Option<String>>::new(),
            "no instance of speed is left"
        );
        let writes = contended.store.submitted_for(&id);
        let landed = writes.last().expect("the merge landed one write");
        assert_eq!(tombstoned_terms(landed), vec!["speed".to_owned(), "speed".to_owned()], "both instances end");
    }

    /// Clause 5.6.17.4: a reified instance without a `datasetId` targets the
    /// default instance, so the NGSI-LD Null as its value deletes that one and
    /// leaves the named instance standing.
    #[tokio::test]
    async fn a_batch_merge_of_a_reified_null_deletes_only_the_default_instance() {
        let contended = contended_service(Watchers::None).await;
        let id = seeded(&contended);

        let result = batch_merge_speed(&contended, &id, &json!({"type": "Property", "value": "urn:ngsi-ld:null"})).await;

        assert_eq!(result.success, vec![id.clone()]);
        assert_eq!(stored_speed_datasets(&contended, &id), vec![Some(DATASET_A.to_owned())]);
    }
}
