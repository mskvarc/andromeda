//! The ports of the stubbed broker: what each answers from its graph, and what
//! it refuses because no test reaches it.

use crate::{
    aggregation_conflict::AggregationConflict,
    append_intent::TemporalObservationIdentity,
    error::TemporalError,
    group_naming::{GroupNaming, NamedGroups},
    local_versions::{HeldVersion, SoughtVersions},
    merged_instances::{AnsweredInstances, SoughtInstances},
    merged_parts::MergedEntity,
    observed_instance::ObservedInstance,
    outcome::TemporalEntityIdOutcome,
    port::{
        captured_history::CapturedHistory,
        held_version_reader::{HeldVersionReader, SettlingVersions},
        history_reader::{
            HistoryStream,
            MergedAggregationOutcome,
            RecordedAttributeShape,
            ShapeHolders,
            TemporalAggregationOutcome,
            TemporalHistoryObservation,
            TemporalHistoryOutcome,
            TemporalHistoryReader,
        },
        mutation_barrier::TemporalMutationBarrier,
        mutator::{TemporalDeleteScope, TemporalMutator},
        paged_history::OpenedPagedHistory,
        read_scope::{ScopeReach, TemporalReadScope, UnrecordedHistory},
    },
    staged_part::StagedInstance,
    stub_broker::{CurrentState, StubBroker},
    temporal_validation_reason::TemporalValidationReason,
};
use andromeda_context_commit::{
    atomic_write::AtomicWrite,
    commit_replay::CommitReplay,
    committer::{CommitFuture, ContextCommitter},
    entity_version::EntityVersion,
    registration_fence::RegistrationFence,
};
use andromeda_context_space::{context_target::ContextTarget, snapshot_target::SnapshotTarget};
use andromeda_entity::{entity_snapshot::EntitySnapshot, error::EntityError, port::entity_snapshot_reader::EntitySnapshotReader};
use andromeda_ngsi_ld_entity::{document::instance_document::InstanceDocument, entity_state::EntityState, entity_types::EntityTypes};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    entity_type_name::EntityTypeName,
    identifier::Identifier,
    instance_identity::InstanceIdentity,
    time::system_instant::SystemInstant,
};
use andromeda_ngsi_ld_model::{
    notification::SysAttrsSnapshot,
    temporal::{TemporalHistoryRow, aggregation_row::TemporalAggregationRow},
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    page_window::PageWindow,
    split_filter::LeafTruths,
    temporal::{compiled::CompiledTemporalQuery, history_delete::TemporalHistoryDeleteScope, instance_page::DirectedPage},
};
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
use async_trait::async_trait;
use cefact_units::UnitCode;
use chrono::{DateTime, Utc};
use futures::{StreamExt, stream};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::Ordering},
};

fn unsupported(method: &str) -> TemporalError {
    panic!("StubBroker::{method} is not exercised by the traversal harness")
}

/// The refusal of an aggregate over a `load` recorded in `KGM` and in `GRM`.
fn mixed_units() -> TemporalError {
    TemporalError::Validation(TemporalValidationReason::MixedAggregation {
        attribute: "https://example.com/load".parse().expect("a valid attribute name"),
        conflict: AggregationConflict::Units {
            first: UnitCode::Kgm,
            second: UnitCode::Grm,
        },
    })
}

#[async_trait]
impl TemporalHistoryReader for StubBroker {
    async fn read_scope<'a>(&self, target: &'a ContextTarget, _reach: ScopeReach<'_>) -> Result<TemporalReadScope<'a>, TemporalError> {
        self.scope_reads.fetch_add(1, Ordering::Relaxed);
        Ok(TemporalReadScope::new(target, UnrecordedHistory::Absent))
    }

    async fn entity_exists(&self, _scope: &TemporalReadScope<'_>, entity_id: &Identifier) -> Result<bool, TemporalError> {
        Ok(self.links.contains_key(entity_id))
    }

    async fn entity_types(&self, _scope: &TemporalReadScope<'_>, entity_ids: &[Identifier]) -> Result<HashMap<Identifier, Vec<EntityTypeName>>, TemporalError> {
        Ok(entity_ids
            .iter()
            .filter(|entity_id| self.links.contains_key(*entity_id))
            .map(|entity_id| {
                (
                    entity_id.clone(),
                    vec!["https://example.com/Thing".parse::<EntityTypeName>().expect("valid type IRI")],
                )
            })
            .collect())
    }

    async fn query_entity_ids(
        &self,
        _scope: &TemporalReadScope<'_>,
        compiled: &CompiledTemporalQuery,
        _window: &PageWindow,
        _count: CountPolicy,
    ) -> Result<TemporalEntityIdOutcome, TemporalError> {
        self.listings
            .lock()
            .expect("the recording lock is never poisoned")
            .push((compiled.entities.clone(), compiled.contributed.clone()));
        Ok(TemporalEntityIdOutcome {
            entity_ids: self.listed.clone(),
            total: None,
        })
    }

    async fn filter_leaf_truths(
        &self,
        _scope: &TemporalReadScope<'_>,
        _compiled: &CompiledTemporalQuery,
        entity_ids: &[Identifier],
        replaced: &[TemporalObservationIdentity],
    ) -> Result<HashMap<Identifier, LeafTruths>, TemporalError> {
        Ok(self.leaf_truths_of(entity_ids, replaced))
    }

    async fn in_effect_scope(
        &self,
        _scope: &TemporalReadScope<'_>,
        _compiled: &CompiledTemporalQuery,
        entity_ids: &[Identifier],
    ) -> Result<HashMap<Identifier, Vec<TemporalHistoryRow>>, TemporalError> {
        Ok(self.in_effect_of(entity_ids))
    }

    async fn window_relationship_instances(
        &self,
        _scope: &TemporalReadScope<'_>,
        _compiled: &CompiledTemporalQuery,
        entity_ids: &[Identifier],
    ) -> Result<HashMap<Identifier, Vec<TemporalHistoryRow>>, TemporalError> {
        Ok(self.window_relationships_of(entity_ids))
    }

    async fn read_page_history(
        &self,
        _scope: &TemporalReadScope<'_>,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
    ) -> Result<HistoryStream, TemporalError> {
        let answers: Vec<_> = entity_ids
            .iter()
            .filter_map(|entity_id| {
                if self.unreadable.contains(entity_id) {
                    return Some(Ok((entity_id.clone(), Err(TemporalError::Persistence(PersistenceFailure::Undecodable)))));
                }
                let observations: Vec<TemporalHistoryObservation> = self
                    .rows_read(entity_id, compiled)
                    .into_iter()
                    .map(|row| TemporalHistoryObservation { row, identity: None })
                    .collect();
                (!observations.is_empty()).then(|| Ok((entity_id.clone(), Ok(TemporalHistoryOutcome { observations }))))
            })
            .collect();
        let pulls = Arc::clone(&self.history_pulls);
        Ok(stream::iter(answers)
            .inspect(move |_| {
                pulls.fetch_add(1, Ordering::Relaxed);
            })
            .boxed())
    }

    async fn open_paged_history(
        &self,
        _scope: &TemporalReadScope<'_>,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
        page: DirectedPage,
        edge_group: u32,
    ) -> Result<OpenedPagedHistory, TemporalError> {
        Ok(self.paged_read(entity_ids, compiled, page, edge_group))
    }

    async fn query_entities_aggregation(
        &self,
        _scope: &TemporalReadScope<'_>,
        entity_ids: &[Identifier],
        _compiled: &CompiledTemporalQuery,
        naming: GroupNaming<'_>,
    ) -> Result<HashMap<Identifier, Result<TemporalAggregationOutcome, TemporalError>>, TemporalError> {
        Ok(entity_ids
            .iter()
            .filter(|entity_id| self.mixing.contains(*entity_id) || !self.aggregated.is_empty())
            .map(|entity_id| {
                let outcome = if self.mixing.contains(entity_id) {
                    Err(mixed_units())
                } else {
                    Ok(TemporalAggregationOutcome {
                        periods: self.named_aggregates(naming),
                        origin: None,
                    })
                };
                (entity_id.clone(), outcome)
            })
            .collect())
    }

    async fn query_merged_entity_aggregation(
        &self,
        _scope: &TemporalReadScope<'_>,
        entity: MergedEntity<'_>,
        _compiled: &CompiledTemporalQuery,
        answered: AnsweredInstances,
        naming: GroupNaming<'_>,
    ) -> Result<MergedAggregationOutcome, TemporalError> {
        if self.mixing.contains(entity.entity_id) {
            return Ok(MergedAggregationOutcome {
                periods: Err(mixed_units()),
                shapes: self.merged_shapes.clone(),
                refusal: None,
            });
        }
        let merged = answered.settle(Vec::new(), entity.restriction, DateTime::UNIX_EPOCH);
        self.merged_entities
            .lock()
            .expect("the recording lock is never poisoned")
            .push((entity.entity_id.clone(), entity.local, entity.entity_types.to_vec()));
        self.merged_answers
            .lock()
            .expect("the recording lock is never poisoned")
            .extend(merged.aggregated);
        Ok(MergedAggregationOutcome {
            periods: Ok(self.named_aggregates(naming)),
            shapes: self.merged_shapes.clone(),
            refusal: merged.refusal,
        })
    }

    async fn recorded_attribute_shapes(
        &self,
        _scope: &TemporalReadScope<'_>,
        attributes: &[AttributeName],
    ) -> Result<HashMap<AttributeName, HashSet<RecordedAttributeShape>>, TemporalError> {
        Ok(self
            .recorded_shapes
            .iter()
            .filter(|(attribute, _)| attributes.contains(attribute))
            .map(|(attribute, shapes)| (attribute.clone(), shapes.clone()))
            .collect())
    }

    async fn held_attribute_shapes(
        &self,
        _scope: &TemporalReadScope<'_>,
        _holders: ShapeHolders<'_>,
        _compiled: &CompiledTemporalQuery,
        _shapes: &HashMap<AttributeName, HashSet<RecordedAttributeShape>>,
    ) -> Result<HashMap<AttributeName, HashSet<RecordedAttributeShape>>, TemporalError> {
        Ok(HashMap::new())
    }
}

#[async_trait]
impl HeldVersionReader for StubBroker {
    async fn held_versions(
        &self,
        _scope: &TemporalReadScope<'_>,
        settling: SettlingVersions<'_>,
        _sought: Vec<SoughtVersions>,
    ) -> Result<Vec<HeldVersion>, TemporalError> {
        self.version_reads.fetch_add(1, Ordering::Relaxed);
        Ok(match settling {
            SettlingVersions::InWindow(_) | SettlingVersions::OfSelectedParts(_) => self.held_versions.clone(),
            SettlingVersions::KeptHere(_) => Vec::new(),
        })
    }
}

/// The current state of one known entity: a `Thing` holding no attribute, at
/// its first version.
fn thing(id: &Identifier) -> EntitySnapshot {
    let thing = "https://example.com/Thing".parse::<EntityTypeName>().expect("valid type IRI");
    EntitySnapshot {
        state: Arc::new(EntityState::new(id.clone(), EntityTypes::one(thing))),
        version: EntityVersion::new(1, 1),
        sys_attrs: SysAttrsSnapshot {
            created_at: DateTime::<Utc>::UNIX_EPOCH,
            modified_at: DateTime::<Utc>::UNIX_EPOCH,
            expires_at: None,
        },
    }
}

impl StubBroker {
    /// The aggregated rows as `naming` names their groups. The stub aggregates
    /// nothing, so rows that read alike are a mistake of the test.
    fn named_aggregates(&self, naming: GroupNaming<'_>) -> Vec<TemporalAggregationRow> {
        match naming.name(self.aggregated.clone()) {
            NamedGroups::Named(rows) => rows,
            NamedGroups::ReadAlike(terms) => panic!("the stub groups nothing by name: {terms:?}"),
        }
    }

    /// Whether `id` names a known entity that has current state.
    fn holds_current_state(&self, id: &Identifier) -> bool {
        matches!(self.current_state, CurrentState::Held) && self.links.contains_key(id)
    }
}

#[async_trait]
impl EntitySnapshotReader for StubBroker {
    async fn get_snapshot(&self, _target: &ContextTarget, id: &Identifier) -> Result<Option<EntitySnapshot>, EntityError> {
        Ok(self.holds_current_state(id).then(|| thing(id)))
    }

    async fn get_snapshot_batch(&self, _target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, EntitySnapshot>, EntityError> {
        Ok(ids.iter().filter(|id| self.holds_current_state(id)).map(|id| (id.clone(), thing(id))).collect())
    }
}

#[async_trait]
impl TemporalMutationBarrier for StubBroker {
    async fn synchronize(&self, _target: &ContextTarget, _entity_id: &Identifier) -> Result<(), TemporalError> {
        Err(unsupported("synchronize"))
    }
}

#[async_trait]
impl CapturedHistory for StubBroker {
    async fn staged_instances(
        &self,
        _branch: &SnapshotTarget,
        _entity_id: &Identifier,
        _sought: SoughtInstances,
    ) -> Result<Vec<StagedInstance>, TemporalError> {
        Err(unsupported("staged_instances"))
    }

    async fn staged_scope_events(&self, _branch: &SnapshotTarget, _entity_id: &Identifier) -> Result<Vec<InstanceDocument>, TemporalError> {
        Err(unsupported("staged_scope_events"))
    }

    async fn remove_staged_instances(&self, _branch: &SnapshotTarget, _entity_id: &Identifier, _instances: &[InstanceIdentity]) -> Result<(), TemporalError> {
        Err(unsupported("remove_staged_instances"))
    }
}

#[async_trait]
impl TemporalMutator for StubBroker {
    async fn entity_exists(&self, _target: &ContextTarget, _entity_id: &Identifier) -> Result<bool, TemporalError> {
        Err(unsupported("entity_exists"))
    }

    async fn attribute_exists(&self, _target: &ContextTarget, _entity_id: &Identifier, _attribute_name: &AttributeName) -> Result<bool, TemporalError> {
        Err(unsupported("attribute_exists"))
    }

    async fn attribute_names_for_entity(&self, _target: &ContextTarget, _entity_id: &Identifier) -> Result<Vec<AttributeName>, TemporalError> {
        Err(unsupported("attribute_names_for_entity"))
    }

    async fn delete_all_for_entity(&self, _target: &ContextTarget, _entity_id: &Identifier) -> Result<u64, TemporalError> {
        Err(unsupported("delete_all_for_entity"))
    }

    async fn delete_attribute(
        &self,
        _target: &ContextTarget,
        _entity_id: &Identifier,
        _attribute_name: &AttributeName,
        _dataset_id: Option<&Identifier>,
        _scope: TemporalDeleteScope,
    ) -> Result<u64, TemporalError> {
        Err(unsupported("delete_attribute"))
    }

    async fn instance_exists(
        &self,
        _target: &ContextTarget,
        _instance: &InstanceIdentity,
        _entity_id: &Identifier,
        _attribute_name: &AttributeName,
    ) -> Result<bool, TemporalError> {
        Err(unsupported("instance_exists"))
    }

    async fn update_instance(
        &self,
        _target: &ContextTarget,
        _instance: &InstanceIdentity,
        _entity_id: &Identifier,
        _attribute_name: &AttributeName,
        _replacement: &ObservedInstance,
    ) -> Result<(), TemporalError> {
        Err(unsupported("update_instance"))
    }

    async fn delete_instance(
        &self,
        _target: &ContextTarget,
        _instance: &InstanceIdentity,
        _entity_id: &Identifier,
        _attribute_name: &AttributeName,
    ) -> Result<(), TemporalError> {
        Err(unsupported("delete_instance"))
    }

    async fn count_history_instances(
        &self,
        _target: &ContextTarget,
        _entity_ids: &[Identifier],
        _scope: &TemporalHistoryDeleteScope,
    ) -> Result<u64, TemporalError> {
        Err(unsupported("count_history_instances"))
    }

    async fn delete_history_instances(
        &self,
        _target: &ContextTarget,
        _entity_ids: &[Identifier],
        _scope: &TemporalHistoryDeleteScope,
    ) -> Result<u64, TemporalError> {
        Err(unsupported("delete_history_instances"))
    }
}

impl ContextCommitter for StubBroker {
    fn commit(&self, _target: &ContextTarget, _accepted_at: SystemInstant, _writes: Vec<AtomicWrite>, _fence: RegistrationFence) -> CommitFuture<'_> {
        Box::pin(async { panic!("commit is not exercised by the traversal harness") })
    }

    fn commit_enqueued(&self, _accepted_at: SystemInstant, _writes: Vec<AtomicWrite>, _fence: RegistrationFence) -> CommitFuture<'_> {
        Box::pin(async { panic!("commit_enqueued is not exercised by the traversal harness") })
    }

    fn commit_replayed(&self, _target: &ContextTarget, _replay: CommitReplay, _writes: Vec<AtomicWrite>) -> CommitFuture<'_> {
        Box::pin(async { panic!("commit_replayed is not exercised by the traversal harness") })
    }
}
