//! A history reader answering from a stubbed broker that records the
//! identifiers each page history read was asked for.

use crate::{
    append_intent::TemporalObservationIdentity,
    error::TemporalError,
    group_naming::GroupNaming,
    merged_instances::AnsweredInstances,
    merged_parts::MergedEntity,
    outcome::TemporalEntityIdOutcome,
    port::{
        history_reader::{HistoryStream, MergedAggregationOutcome, RecordedAttributeShape, ShapeHolders, TemporalAggregationOutcome, TemporalHistoryReader},
        paged_history::OpenedPagedHistory,
        read_scope::{ScopeReach, TemporalReadScope},
    },
    stub_broker::StubBroker,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::TemporalHistoryRow;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    page_window::PageWindow,
    split_filter::LeafTruths,
    temporal::{compiled::CompiledTemporalQuery, instance_page::DirectedPage},
};
use async_trait::async_trait;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

/// The reader of `broker` that notes each page history read it serves, a
/// paged read among them.
pub(super) struct RecordingReader {
    /// The broker every read is answered by.
    broker: Arc<StubBroker>,
    /// The identifiers each page history read, paged or not, was asked for,
    /// in order.
    reads: Mutex<Vec<Vec<Identifier>>>,
    /// The query each unpaged history read ran, in order.
    queries: Mutex<Vec<CompiledTemporalQuery>>,
}

impl RecordingReader {
    pub(super) fn over(broker: StubBroker) -> RecordingReader {
        RecordingReader {
            broker: Arc::new(broker),
            reads: Mutex::new(Vec::new()),
            queries: Mutex::new(Vec::new()),
        }
    }

    /// The query each unpaged history read ran, in the order the reads ran.
    pub(super) fn history_queries(&self) -> Vec<CompiledTemporalQuery> {
        self.queries.lock().expect("the recording lock is never poisoned").clone()
    }

    /// The identifiers each page history read was asked for, in the order the
    /// reads ran.
    pub(super) fn history_reads(&self) -> Vec<Vec<Identifier>> {
        self.reads.lock().expect("the recording lock is never poisoned").clone()
    }

    /// How many Entity histories the reads have handed over so far.
    pub(super) fn history_pulls(&self) -> usize {
        self.broker.history_pulls()
    }

    /// How many paged reads were finished without their history being read.
    pub(super) fn finished_reads(&self) -> usize {
        self.broker.finished_reads()
    }
}

#[async_trait]
impl TemporalHistoryReader for RecordingReader {
    async fn read_scope<'a>(&self, target: &'a ContextTarget, reach: ScopeReach<'_>) -> Result<TemporalReadScope<'a>, TemporalError> {
        self.broker.read_scope(target, reach).await
    }

    async fn entity_exists(&self, scope: &TemporalReadScope<'_>, entity_id: &Identifier) -> Result<bool, TemporalError> {
        TemporalHistoryReader::entity_exists(self.broker.as_ref(), scope, entity_id).await
    }

    async fn entity_types(&self, scope: &TemporalReadScope<'_>, entity_ids: &[Identifier]) -> Result<HashMap<Identifier, Vec<EntityTypeName>>, TemporalError> {
        self.broker.entity_types(scope, entity_ids).await
    }

    async fn query_entity_ids(
        &self,
        scope: &TemporalReadScope<'_>,
        compiled: &CompiledTemporalQuery,
        window: &PageWindow,
        count: CountPolicy,
    ) -> Result<TemporalEntityIdOutcome, TemporalError> {
        self.broker.query_entity_ids(scope, compiled, window, count).await
    }

    async fn filter_leaf_truths(
        &self,
        scope: &TemporalReadScope<'_>,
        compiled: &CompiledTemporalQuery,
        entity_ids: &[Identifier],
        replaced: &[TemporalObservationIdentity],
    ) -> Result<HashMap<Identifier, LeafTruths>, TemporalError> {
        self.broker.filter_leaf_truths(scope, compiled, entity_ids, replaced).await
    }

    async fn in_effect_scope(
        &self,
        scope: &TemporalReadScope<'_>,
        compiled: &CompiledTemporalQuery,
        entity_ids: &[Identifier],
    ) -> Result<HashMap<Identifier, Vec<TemporalHistoryRow>>, TemporalError> {
        self.broker.in_effect_scope(scope, compiled, entity_ids).await
    }

    async fn window_relationship_instances(
        &self,
        scope: &TemporalReadScope<'_>,
        compiled: &CompiledTemporalQuery,
        entity_ids: &[Identifier],
    ) -> Result<HashMap<Identifier, Vec<TemporalHistoryRow>>, TemporalError> {
        self.broker.window_relationship_instances(scope, compiled, entity_ids).await
    }

    async fn read_page_history(
        &self,
        scope: &TemporalReadScope<'_>,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
    ) -> Result<HistoryStream, TemporalError> {
        self.reads.lock().expect("the recording lock is never poisoned").push(entity_ids.to_vec());
        self.queries.lock().expect("the recording lock is never poisoned").push(compiled.clone());
        self.broker.read_page_history(scope, entity_ids, compiled).await
    }

    async fn open_paged_history(
        &self,
        scope: &TemporalReadScope<'_>,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
        page: DirectedPage,
        edge_group: u32,
    ) -> Result<OpenedPagedHistory, TemporalError> {
        self.reads.lock().expect("the recording lock is never poisoned").push(entity_ids.to_vec());
        self.broker.open_paged_history(scope, entity_ids, compiled, page, edge_group).await
    }

    async fn query_entities_aggregation(
        &self,
        scope: &TemporalReadScope<'_>,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
        naming: GroupNaming<'_>,
    ) -> Result<HashMap<Identifier, Result<TemporalAggregationOutcome, TemporalError>>, TemporalError> {
        self.broker.query_entities_aggregation(scope, entity_ids, compiled, naming).await
    }

    async fn query_merged_entity_aggregation(
        &self,
        scope: &TemporalReadScope<'_>,
        entity: MergedEntity<'_>,
        compiled: &CompiledTemporalQuery,
        answered: AnsweredInstances,
        naming: GroupNaming<'_>,
    ) -> Result<MergedAggregationOutcome, TemporalError> {
        self.broker.query_merged_entity_aggregation(scope, entity, compiled, answered, naming).await
    }

    async fn recorded_attribute_shapes(
        &self,
        scope: &TemporalReadScope<'_>,
        attributes: &[AttributeName],
    ) -> Result<HashMap<AttributeName, HashSet<RecordedAttributeShape>>, TemporalError> {
        self.broker.recorded_attribute_shapes(scope, attributes).await
    }

    async fn held_attribute_shapes(
        &self,
        scope: &TemporalReadScope<'_>,
        holders: ShapeHolders<'_>,
        compiled: &CompiledTemporalQuery,
        shapes: &HashMap<AttributeName, HashSet<RecordedAttributeShape>>,
    ) -> Result<HashMap<AttributeName, HashSet<RecordedAttributeShape>>, TemporalError> {
        self.broker.held_attribute_shapes(scope, holders, compiled, shapes).await
    }
}
