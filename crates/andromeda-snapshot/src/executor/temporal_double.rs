//! A temporal service over a store that only judges a split query's filters and
//! says what a Snapshot's branch holds, for the tests of what a capture keeps of
//! the histories it was handed.
//!
//! Every port the reduction of a page never reaches panics, so a test that
//! reaches one says so.

use crate::executor::branch_histories::SettledDocument;
use andromeda_configuration::schema::{request_limits::RequestLimitsConfig, temporal::query::DEFAULT_MAX_AGGREGATION_INSTANCES};
use andromeda_context_commit::{
    atomic_write::AtomicWrite,
    commit_replay::CommitReplay,
    committer::{CommitFuture, ContextCommitter},
    registration_fence::RegistrationFence,
};
use andromeda_context_space::{context_target::ContextTarget, snapshot_target::SnapshotTarget};
use andromeda_entity::{
    change_notifier::{ChangeNotifier, SubscriptionMatching},
    configured_policy::{filter_complexity_limits, payload_budget},
    entity_snapshot::EntitySnapshot,
    error::EntityError,
    port::entity_snapshot_reader::EntitySnapshotReader,
};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_linked_retrieval::admission::TemporalJoin;
use andromeda_ngsi_ld_entity::document::instance_document::{InstanceDocument, restatement::InstanceMoment};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    capture_mark::{CaptureMark, HolderSet},
    entity_type_name::EntityTypeName,
    identifier::Identifier,
    instance_identity::InstanceIdentity,
    time::system_instant::SystemInstant,
};
use andromeda_ngsi_ld_model::temporal::TemporalHistoryRow;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    filter::language_targeting::LanguageTargeting,
    geo::near_distance_band::NearDistanceBand,
    page_window::PageWindow,
    split_filter::LeafTruths,
    temporal::{compiled::CompiledTemporalQuery, history_delete::TemporalHistoryDeleteScope, instance_page::DirectedPage},
};
use andromeda_retry::retry_delay::RetryDelay;
use andromeda_temporal::{
    append_intent::TemporalObservationIdentity,
    error::TemporalError,
    group_naming::GroupNaming,
    instance_limits::TemporalInstanceLimits,
    local_versions::{HeldVersion, SoughtVersions},
    merged_instances::{AnsweredInstances, SoughtInstances},
    merged_parts::MergedEntity,
    observed_instance::ObservedInstance,
    outcome::TemporalEntityIdOutcome,
    port::{
        captured_history::CapturedHistory,
        held_version_reader::{HeldVersionReader, SettlingVersions},
        history_reader::{HistoryStream, MergedAggregationOutcome, RecordedAttributeShape, ShapeHolders, TemporalAggregationOutcome, TemporalHistoryReader},
        mutation_barrier::TemporalMutationBarrier,
        mutator::{TemporalDeleteScope, TemporalMutator},
        paged_history::OpenedPagedHistory,
        read_scope::{ScopeReach, TemporalReadScope, UnrecordedHistory},
        service_ports::TemporalServicePorts,
    },
    service::TemporalService,
    service_limits::TemporalServiceLimits,
    staged_part::StagedInstance,
    temporal_write_admission::TemporalWriteAdmission,
};
use async_trait::async_trait;
use std::{
    collections::{HashMap, HashSet},
    slice,
    sync::{Arc, Mutex},
    time::Duration,
};

/// The instances a Snapshot's branch holds.
#[derive(Default)]
pub(super) struct BranchInstances {
    /// Those of each entity, the Scope events among them.
    held: HashMap<Identifier, Vec<(AttributeName, InstanceDocument)>>,
    /// How often the branch was read.
    pub(super) reads: usize,
    /// The Scope events in effect this broker holds of each entity, beside the
    /// branch.
    pub(super) scopes_here: HashMap<Identifier, Vec<TemporalHistoryRow>>,
    /// How often those were read.
    pub(super) scope_reads: usize,
}

impl BranchInstances {
    /// Store `settled` as a write into the branch does: it replaces the instance
    /// an `instanceId` names, and names one without by `mark`.
    pub(super) fn store(&mut self, settled: &SettledDocument, mark: CaptureMark) {
        let SettledDocument { document, renamed } = settled;
        let held = self.held.entry(document.id().expect("an identified entity").clone()).or_default();
        let is_one_of = |held: &InstanceDocument, identities: &[InstanceIdentity]| {
            let identity = held.instance_id().cloned().map(InstanceIdentity::from_identifier);
            identity.is_some_and(|identity| identities.contains(&identity))
        };
        held.retain(|(_, instance)| !is_one_of(instance, renamed));
        for (name, instance) in document.instances() {
            let mut stored = instance.clone();
            if !name.is_scope() {
                let identity = instance
                    .instance_id()
                    .cloned()
                    .map_or_else(|| mark.mint(HolderSet::default()), InstanceIdentity::from_identifier);
                held.retain(|(_, instance)| !is_one_of(instance, slice::from_ref(&identity)));
                stored.set_instance_id(Some(identity.into_identifier().expect("a valid identifier")));
            }
            held.push((name.clone(), stored));
        }
    }

    /// The instances held of the entity `entity_id`.
    pub(super) fn of(&self, entity_id: &Identifier) -> impl Iterator<Item = (&AttributeName, &InstanceDocument)> {
        self.held.get(entity_id).into_iter().flatten().map(|(name, instance)| (name, instance))
    }
}

/// What the store holds.
struct JudgedParts {
    /// The parts of a split query's entities, by the truth of each filter leaf
    /// over them.
    truths: HashMap<Identifier, LeafTruths>,
    /// What a Snapshot's branch holds.
    branch: Arc<Mutex<BranchInstances>>,
}

/// A service whose store reads `truths` as the leaves of a split query's filters
/// over what it holds of each entity, and answers nothing else.
pub(super) fn judging(truths: impl IntoIterator<Item = (Identifier, LeafTruths)>) -> TemporalService {
    serving(JudgedParts {
        truths: truths.into_iter().collect(),
        branch: Arc::default(),
    })
}

/// A service whose store holds what `branch` says of a Snapshot's branch, and
/// answers nothing else.
pub(super) fn holding(branch: Arc<Mutex<BranchInstances>>) -> TemporalService {
    serving(JudgedParts {
        truths: HashMap::new(),
        branch,
    })
}

/// A service over `parts`.
fn serving(parts: JudgedParts) -> TemporalService {
    let parts = Arc::new(parts);
    let limits = RequestLimitsConfig::default();
    TemporalService::new(
        TemporalServicePorts {
            entity_snapshots: Arc::clone(&parts) as Arc<dyn EntitySnapshotReader>,
            reader: Arc::clone(&parts) as Arc<dyn TemporalHistoryReader>,
            version_reader: Arc::clone(&parts) as Arc<dyn HeldVersionReader>,
            mutation_barrier: Arc::clone(&parts) as Arc<dyn TemporalMutationBarrier>,
            mutator: Arc::clone(&parts) as Arc<dyn TemporalMutator>,
            captured_history: Arc::clone(&parts) as Arc<dyn CapturedHistory>,
            writes: Arc::clone(&parts) as Arc<dyn ContextCommitter>,
            retry_delay: parts as Arc<dyn RetryDelay>,
        },
        TemporalWriteAdmission::new(
            JsonLdEngine::builder().allow_remote(false).build().expect("build engine"),
            payload_budget(&limits),
        ),
        Arc::new(ChangeNotifier::new(None, SubscriptionMatching::Absent)),
        TemporalServiceLimits {
            instance_limits: TemporalInstanceLimits {
                default_page: 100,
                maximum: 1000,
                edge_group: 100_000,
                aggregation_instances: DEFAULT_MAX_AGGREGATION_INSTANCES,
            },
            delete_by_query_max_matches: 100,
            aggregation_grouping_max_groups: 100,
            near_band: NearDistanceBand::Refused,
            language_targeting: LanguageTargeting::Specification,
            filter_complexity: filter_complexity_limits(&limits),
        },
        None,
        TemporalJoin::Spec,
    )
}

/// The panic of a port no test reaches.
fn unreached(method: &str) -> ! {
    panic!("{method} is not reached by the reduction of a page")
}

#[async_trait]
impl TemporalHistoryReader for JudgedParts {
    async fn read_scope<'a>(&self, target: &'a ContextTarget, _reach: ScopeReach<'_>) -> Result<TemporalReadScope<'a>, TemporalError> {
        Ok(TemporalReadScope::new(target, UnrecordedHistory::Absent))
    }

    async fn filter_leaf_truths(
        &self,
        _scope: &TemporalReadScope<'_>,
        _compiled: &CompiledTemporalQuery,
        entity_ids: &[Identifier],
        _replaced: &[TemporalObservationIdentity],
    ) -> Result<HashMap<Identifier, LeafTruths>, TemporalError> {
        let judged = entity_ids
            .iter()
            .filter_map(|entity_id| Some((entity_id.clone(), self.truths.get(entity_id)?.clone())));
        Ok(judged.collect())
    }

    async fn entity_exists(&self, _scope: &TemporalReadScope<'_>, _entity_id: &Identifier) -> Result<bool, TemporalError> {
        unreached("entity_exists")
    }

    async fn entity_types(
        &self,
        _scope: &TemporalReadScope<'_>,
        _entity_ids: &[Identifier],
    ) -> Result<HashMap<Identifier, Vec<EntityTypeName>>, TemporalError> {
        unreached("entity_types")
    }

    async fn query_entity_ids(
        &self,
        _scope: &TemporalReadScope<'_>,
        _compiled: &CompiledTemporalQuery,
        _window: &PageWindow,
        _count: CountPolicy,
    ) -> Result<TemporalEntityIdOutcome, TemporalError> {
        unreached("query_entity_ids")
    }

    async fn in_effect_scope(
        &self,
        _scope: &TemporalReadScope<'_>,
        _compiled: &CompiledTemporalQuery,
        entity_ids: &[Identifier],
    ) -> Result<HashMap<Identifier, Vec<TemporalHistoryRow>>, TemporalError> {
        let mut branch = self.branch.lock().expect("no test panics holding the branch");
        branch.scope_reads += 1;
        let held = entity_ids
            .iter()
            .filter_map(|entity_id| Some((entity_id.clone(), branch.scopes_here.get(entity_id)?.clone())));
        Ok(held.collect())
    }

    async fn window_relationship_instances(
        &self,
        _scope: &TemporalReadScope<'_>,
        _compiled: &CompiledTemporalQuery,
        _entity_ids: &[Identifier],
    ) -> Result<HashMap<Identifier, Vec<TemporalHistoryRow>>, TemporalError> {
        unreached("window_relationship_instances")
    }

    async fn read_page_history(
        &self,
        _scope: &TemporalReadScope<'_>,
        _entity_ids: &[Identifier],
        _compiled: &CompiledTemporalQuery,
    ) -> Result<HistoryStream, TemporalError> {
        unreached("read_page_history")
    }

    async fn open_paged_history(
        &self,
        _scope: &TemporalReadScope<'_>,
        _entity_ids: &[Identifier],
        _compiled: &CompiledTemporalQuery,
        _page: DirectedPage,
        _edge_group: u32,
    ) -> Result<OpenedPagedHistory, TemporalError> {
        unreached("open_paged_history")
    }

    async fn query_entities_aggregation(
        &self,
        _scope: &TemporalReadScope<'_>,
        _entity_ids: &[Identifier],
        _compiled: &CompiledTemporalQuery,
        _naming: GroupNaming<'_>,
    ) -> Result<HashMap<Identifier, Result<TemporalAggregationOutcome, TemporalError>>, TemporalError> {
        unreached("query_entities_aggregation")
    }

    async fn query_merged_entity_aggregation(
        &self,
        _scope: &TemporalReadScope<'_>,
        _entity: MergedEntity<'_>,
        _compiled: &CompiledTemporalQuery,
        _answered: AnsweredInstances,
        _naming: GroupNaming<'_>,
    ) -> Result<MergedAggregationOutcome, TemporalError> {
        unreached("query_merged_entity_aggregation")
    }

    async fn recorded_attribute_shapes(
        &self,
        _scope: &TemporalReadScope<'_>,
        _attributes: &[AttributeName],
    ) -> Result<HashMap<AttributeName, HashSet<RecordedAttributeShape>>, TemporalError> {
        unreached("recorded_attribute_shapes")
    }

    async fn held_attribute_shapes(
        &self,
        _scope: &TemporalReadScope<'_>,
        _holders: ShapeHolders<'_>,
        _compiled: &CompiledTemporalQuery,
        _shapes: &HashMap<AttributeName, HashSet<RecordedAttributeShape>>,
    ) -> Result<HashMap<AttributeName, HashSet<RecordedAttributeShape>>, TemporalError> {
        unreached("held_attribute_shapes")
    }
}

#[async_trait]
impl HeldVersionReader for JudgedParts {
    async fn held_versions(
        &self,
        _scope: &TemporalReadScope<'_>,
        _settling: SettlingVersions<'_>,
        _sought: Vec<SoughtVersions>,
    ) -> Result<Vec<HeldVersion>, TemporalError> {
        Ok(Vec::new())
    }
}

#[async_trait]
impl EntitySnapshotReader for JudgedParts {
    async fn get_snapshot(&self, _target: &ContextTarget, _id: &Identifier) -> Result<Option<EntitySnapshot>, EntityError> {
        unreached("get_snapshot")
    }

    async fn get_snapshot_batch(&self, _target: &ContextTarget, _ids: &[Identifier]) -> Result<HashMap<Identifier, EntitySnapshot>, EntityError> {
        unreached("get_snapshot_batch")
    }
}

#[async_trait]
impl TemporalMutationBarrier for JudgedParts {
    async fn synchronize(&self, _target: &ContextTarget, _entity_id: &Identifier) -> Result<(), TemporalError> {
        Ok(())
    }
}

#[async_trait]
impl CapturedHistory for JudgedParts {
    async fn staged_instances(&self, _branch: &SnapshotTarget, entity_id: &Identifier, sought: SoughtInstances) -> Result<Vec<StagedInstance>, TemporalError> {
        let mut branch = self.branch.lock().expect("no test panics holding the branch");
        branch.reads += 1;
        let is_sought = |name: &AttributeName, instance: &InstanceDocument| {
            let identity = instance.instance_id().cloned().map(InstanceIdentity::from_identifier);
            identity.is_some_and(|identity| sought.identities.contains(&identity))
                || InstanceMoment::of(instance)
                    .dated()
                    .zip(sought.dated.get(name))
                    .is_some_and(|(dated, instants)| instants.contains(&dated))
        };
        let held = branch.of(entity_id).filter(|(name, instance)| !name.is_scope() && is_sought(name, instance));
        Ok(held
            .map(|(name, instance)| StagedInstance {
                attribute_name: name.clone(),
                document: instance.clone(),
            })
            .collect())
    }

    async fn staged_scope_events(&self, _branch: &SnapshotTarget, entity_id: &Identifier) -> Result<Vec<InstanceDocument>, TemporalError> {
        let mut branch = self.branch.lock().expect("no test panics holding the branch");
        branch.reads += 1;
        let events = branch.of(entity_id).filter(|(name, _)| name.is_scope());
        Ok(events.map(|(_, event)| event.clone()).collect())
    }

    async fn remove_staged_instances(&self, _branch: &SnapshotTarget, _entity_id: &Identifier, _instances: &[InstanceIdentity]) -> Result<(), TemporalError> {
        unreached("remove_staged_instances")
    }
}

#[async_trait]
impl TemporalMutator for JudgedParts {
    async fn entity_exists(&self, _target: &ContextTarget, _entity_id: &Identifier) -> Result<bool, TemporalError> {
        unreached("entity_exists")
    }

    async fn attribute_exists(&self, _target: &ContextTarget, _entity_id: &Identifier, _attribute_name: &AttributeName) -> Result<bool, TemporalError> {
        unreached("attribute_exists")
    }

    async fn attribute_names_for_entity(&self, _target: &ContextTarget, _entity_id: &Identifier) -> Result<Vec<AttributeName>, TemporalError> {
        unreached("attribute_names_for_entity")
    }

    async fn delete_all_for_entity(&self, _target: &ContextTarget, _entity_id: &Identifier) -> Result<u64, TemporalError> {
        unreached("delete_all_for_entity")
    }

    async fn delete_attribute(
        &self,
        _target: &ContextTarget,
        _entity_id: &Identifier,
        _attribute_name: &AttributeName,
        _dataset_id: Option<&Identifier>,
        _scope: TemporalDeleteScope,
    ) -> Result<u64, TemporalError> {
        unreached("delete_attribute")
    }

    async fn instance_exists(
        &self,
        _target: &ContextTarget,
        _instance: &InstanceIdentity,
        _entity_id: &Identifier,
        _attribute_name: &AttributeName,
    ) -> Result<bool, TemporalError> {
        unreached("instance_exists")
    }

    async fn update_instance(
        &self,
        _target: &ContextTarget,
        _instance: &InstanceIdentity,
        _entity_id: &Identifier,
        _attribute_name: &AttributeName,
        _replacement: &ObservedInstance,
    ) -> Result<(), TemporalError> {
        unreached("update_instance")
    }

    async fn delete_instance(
        &self,
        _target: &ContextTarget,
        _instance: &InstanceIdentity,
        _entity_id: &Identifier,
        _attribute_name: &AttributeName,
    ) -> Result<(), TemporalError> {
        unreached("delete_instance")
    }

    async fn count_history_instances(
        &self,
        _target: &ContextTarget,
        _entity_ids: &[Identifier],
        _scope: &TemporalHistoryDeleteScope,
    ) -> Result<u64, TemporalError> {
        unreached("count_history_instances")
    }

    async fn delete_history_instances(
        &self,
        _target: &ContextTarget,
        _entity_ids: &[Identifier],
        _scope: &TemporalHistoryDeleteScope,
    ) -> Result<u64, TemporalError> {
        unreached("delete_history_instances")
    }
}

impl ContextCommitter for JudgedParts {
    fn commit(&self, _target: &ContextTarget, _accepted_at: SystemInstant, _writes: Vec<AtomicWrite>, _fence: RegistrationFence) -> CommitFuture<'_> {
        unreached("commit")
    }

    fn commit_enqueued(&self, _accepted_at: SystemInstant, _writes: Vec<AtomicWrite>, _fence: RegistrationFence) -> CommitFuture<'_> {
        unreached("commit_enqueued")
    }

    fn commit_replayed(&self, _target: &ContextTarget, _replay: CommitReplay, _writes: Vec<AtomicWrite>) -> CommitFuture<'_> {
        unreached("commit_replayed")
    }
}

#[async_trait]
impl RetryDelay for JudgedParts {
    async fn wait(&self, _delay: Duration) {
        unreached("wait")
    }
}
