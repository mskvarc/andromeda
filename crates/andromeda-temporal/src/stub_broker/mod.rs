//! A temporal service over one stubbed broker, for the tests that exercise
//! what the service does with what its ports answer.
//!
//! The broker's history is spelled as "this entity links to those": every
//! known entity has one plain observation and one Relationship observation per
//! identifier it links to. Everything else a port could be asked panics, so a
//! test that reaches it says so.

use crate::{
    append_intent::TemporalObservationIdentity,
    instance_limits::TemporalInstanceLimits,
    local_versions::HeldVersion,
    merged_parts::LocalPart,
    port::{
        captured_history::CapturedHistory,
        held_version_reader::HeldVersionReader,
        history_reader::{RecordedAttributeShape, TemporalHistoryReader},
        mutation_barrier::TemporalMutationBarrier,
        mutator::TemporalMutator,
        service_ports::TemporalServicePorts,
    },
    remote_linked::RemoteTemporalLinkedSource,
    service::TemporalService,
    service_limits::TemporalServiceLimits,
    temporal_write_admission::TemporalWriteAdmission,
};
use andromeda_configuration::schema::{request_limits::RequestLimitsConfig, temporal::query::DEFAULT_MAX_AGGREGATION_INSTANCES};
use andromeda_context_commit::committer::ContextCommitter;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{
    change_notifier::{ChangeNotifier, SubscriptionMatching},
    configured_policy::{filter_complexity_limits, payload_budget},
    port::entity_snapshot_reader::EntitySnapshotReader,
};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_linked_retrieval::admission::TemporalJoin;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{TemporalHistoryRow, aggregation_row::TemporalAggregationRow};
use andromeda_ngsi_ld_query::{
    entity_selection::EntitySelection,
    filter::{compilation::FilterAdmission, language_targeting::LanguageTargeting},
    geo::near_distance_band::NearDistanceBand,
    split_filter::LeafTruths,
    temporal::contributed_entities::ContributedEntities,
};
use andromeda_ngsi_ld_request::query::temporal::{TemporalQueryParameters, admitted::AdmittedTemporalRequest, operation::TemporalQueryOperation};
use andromeda_retry::retry_delay::RetryDelay;
use async_trait::async_trait;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// The history the stubbed broker reads for one entity.
mod linked_history;
/// The paged read of the stubbed broker.
mod paged_history;
/// The ports the stubbed broker implements.
mod ports;

pub(crate) fn uri(value: &str) -> Identifier {
    value.parse().expect("valid URI")
}

pub(crate) const fn live_target() -> ContextTarget {
    ContextTarget::Live
}

/// A broker whose history holds, for each entity, one Relationship observation
/// per identifier that entity links to.
///
/// The graph is spelled as "this entity links to those", which is all the
/// traversal reads: how far it walks and what it refuses to walk twice.
pub(crate) struct StubBroker {
    /// Each entity's outgoing links, in declaration order.
    links: HashMap<Identifier, Vec<Identifier>>,
    /// Whether the entities have current state beside their history, which a
    /// clause 5.6.6 deletion removes while the Temporal Evolution stands.
    current_state: CurrentState,
    /// The aggregate rows every aggregation answers with.
    aggregated: Vec<TemporalAggregationRow>,
    /// The shapes of the instances every merged aggregation is over.
    merged_shapes: HashMap<AttributeName, HashSet<RecordedAttributeShape>>,
    /// The shapes each attribute was recorded with, whichever entity holds it.
    recorded_shapes: HashMap<AttributeName, HashSet<RecordedAttributeShape>>,
    /// The entities whose instances, merged or not, mix units within a period.
    mixing: HashSet<Identifier>,
    /// The answered instances each merged aggregation was handed that stand, a
    /// broker holding none of them itself, as the rows it aggregates.
    merged_answers: Mutex<Vec<TemporalHistoryRow>>,
    /// Each entity a merged aggregation ran for, whether its local part joined,
    /// and the types it was named with, in order.
    merged_entities: Mutex<Vec<(Identifier, LocalPart, Vec<EntityTypeName>)>>,
    /// The entity selection each identifier listing ran under, beside the
    /// contributed entities it exempted, in order.
    listings: Mutex<Vec<(EntitySelection, ContributedEntities)>>,
    /// How many times a read scope was asked for.
    scope_reads: AtomicUsize,
    /// The page of history an entity reads as in place of its links.
    pages: HashMap<Identifier, Vec<TemporalHistoryRow>>,
    /// What the store reads of a split query's filter leaves over each entity.
    leaf_truths: HashMap<Identifier, LeafTruths>,
    /// What it reads of them without the observations another part replaces.
    leaf_truths_without: HashMap<Identifier, LeafTruths>,
    /// The versions held of the instances other holders answered.
    held_versions: Vec<HeldVersion>,
    /// How many times such versions were looked for.
    version_reads: AtomicUsize,
    /// The Scope each entity holds in effect when a split query's window opens.
    in_effect: HashMap<Identifier, Vec<TemporalHistoryRow>>,
    /// Each entity's hop Relationship instances inside a split query's window.
    window_relationships: HashMap<Identifier, Vec<TemporalHistoryRow>>,
    /// The identifiers every listing answers with, in the page's order.
    listed: Vec<Identifier>,
    /// The entities whose stored history does not read back.
    unreadable: HashSet<Identifier>,
    /// The entities whose edges a paged read reads do not read back.
    unreadable_edges: HashSet<Identifier>,
    /// The entities whose kept counts a paged read reads do not read back.
    unreadable_counts: HashSet<Identifier>,
    /// How many Entity histories the page reads have handed over.
    history_pulls: Arc<AtomicUsize>,
    /// How many paged reads were finished without their history being read.
    finished_reads: Arc<AtomicUsize>,
}

/// Whether the stubbed entities have current state.
#[derive(Debug, Clone, Copy)]
pub(crate) enum CurrentState {
    /// Every known entity has current state.
    Held,
    /// No entity has current state, only history.
    Deleted,
}

impl StubBroker {
    pub(crate) fn new(links: impl IntoIterator<Item = (Identifier, Vec<Identifier>)>) -> StubBroker {
        StubBroker {
            links: links.into_iter().collect(),
            current_state: CurrentState::Held,
            aggregated: Vec::new(),
            merged_shapes: HashMap::new(),
            recorded_shapes: HashMap::new(),
            mixing: HashSet::new(),
            merged_answers: Mutex::new(Vec::new()),
            merged_entities: Mutex::new(Vec::new()),
            listings: Mutex::new(Vec::new()),
            scope_reads: AtomicUsize::new(0),
            pages: HashMap::new(),
            leaf_truths: HashMap::new(),
            leaf_truths_without: HashMap::new(),
            held_versions: Vec::new(),
            version_reads: AtomicUsize::new(0),
            in_effect: HashMap::new(),
            window_relationships: HashMap::new(),
            listed: Vec::new(),
            unreadable: HashSet::new(),
            unreadable_edges: HashSet::new(),
            unreadable_counts: HashSet::new(),
            history_pulls: Arc::new(AtomicUsize::new(0)),
            finished_reads: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// How many Entity histories the page reads have handed over so far.
    pub(crate) fn history_pulls(&self) -> usize {
        self.history_pulls.load(Ordering::Relaxed)
    }

    /// How many paged reads were finished without their history being read.
    pub(crate) fn finished_reads(&self) -> usize {
        self.finished_reads.load(Ordering::Relaxed)
    }

    /// The same broker listing `entity_ids`, in that order, for every query.
    pub(crate) fn listing(mut self, entity_ids: impl IntoIterator<Item = Identifier>) -> StubBroker {
        self.listed = entity_ids.into_iter().collect();
        self
    }

    /// The same broker with the stored history of `entity_id` not reading
    /// back.
    pub(crate) fn unreadable(mut self, entity_id: Identifier) -> StubBroker {
        self.links.entry(entity_id.clone()).or_default();
        self.unreadable.insert(entity_id);
        self
    }

    /// The same broker with the edges a paged read reads of `entity_id` not
    /// reading back, while its stored history still does.
    pub(crate) fn unreadable_edges(mut self, entity_id: Identifier) -> StubBroker {
        self.unreadable_edges.insert(entity_id);
        self
    }

    /// The same broker with the kept counts a paged read reads of `entity_id`
    /// not reading back, while its edges and stored history still do.
    pub(crate) fn unreadable_counts(mut self, entity_id: Identifier) -> StubBroker {
        self.unreadable_counts.insert(entity_id);
        self
    }

    /// The same broker reading `truths` as a split query's leaves over
    /// `entity_id`.
    pub(crate) fn judging(mut self, entity_id: Identifier, truths: LeafTruths) -> StubBroker {
        self.leaf_truths.insert(entity_id, truths);
        self
    }

    /// The same broker reading `truths` as those leaves once any of what it holds is
    /// left out for a later version of another part.
    pub(crate) fn judging_without(mut self, entity_id: Identifier, truths: LeafTruths) -> StubBroker {
        self.leaf_truths_without.insert(entity_id, truths);
        self
    }

    /// The same broker holding `versions` of the instances other holders answer, none
    /// of which a filter keeps.
    pub(crate) fn holding_versions(mut self, versions: Vec<HeldVersion>) -> StubBroker {
        self.held_versions = versions;
        self
    }

    /// How many times versions of answered instances were looked for.
    pub(crate) fn version_reads(&self) -> usize {
        self.version_reads.load(Ordering::Relaxed)
    }

    /// The same broker holding the Scope event `rows` of `entity_id` in effect
    /// when a split query's window opens.
    pub(crate) fn holding_in_effect(mut self, entity_id: Identifier, rows: Vec<TemporalHistoryRow>) -> StubBroker {
        self.in_effect.insert(entity_id, rows);
        self
    }

    /// The same broker holding `rows` of `entity_id`'s hop Relationships
    /// inside a split query's window.
    pub(crate) fn relating(mut self, entity_id: Identifier, rows: Vec<TemporalHistoryRow>) -> StubBroker {
        self.window_relationships.insert(entity_id, rows);
        self
    }

    /// The entries of `held` for the entities of `entity_ids`.
    fn of_entities<T: Clone>(held: &HashMap<Identifier, T>, entity_ids: &[Identifier]) -> HashMap<Identifier, T> {
        entity_ids
            .iter()
            .filter_map(|entity_id| Some((entity_id.clone(), held.get(entity_id)?.clone())))
            .collect()
    }

    /// The leaf truths the broker reads over `entity_ids` without what `replaced`
    /// names.
    pub(crate) fn leaf_truths_of(&self, entity_ids: &[Identifier], replaced: &[TemporalObservationIdentity]) -> HashMap<Identifier, LeafTruths> {
        let truths = if replaced.is_empty() { &self.leaf_truths } else { &self.leaf_truths_without };
        StubBroker::of_entities(truths, entity_ids)
    }

    /// The in-effect Scope rows the broker holds of `entity_ids`.
    pub(crate) fn in_effect_of(&self, entity_ids: &[Identifier]) -> HashMap<Identifier, Vec<TemporalHistoryRow>> {
        let mut held = StubBroker::of_entities(&self.in_effect, entity_ids);
        for rows in held.values_mut() {
            rows.retain(|row| row.attribute_name.is_scope());
        }
        held.retain(|_, rows| !rows.is_empty());
        held
    }

    /// The window Relationship rows the broker holds of `entity_ids`.
    pub(crate) fn window_relationships_of(&self, entity_ids: &[Identifier]) -> HashMap<Identifier, Vec<TemporalHistoryRow>> {
        StubBroker::of_entities(&self.window_relationships, entity_ids)
    }

    /// The same graph with `entity_id` known and reading as `rows`, whatever
    /// the window, the way a store answers one page of its history.
    pub(crate) fn paging(mut self, entity_id: Identifier, rows: Vec<TemporalHistoryRow>) -> StubBroker {
        self.links.entry(entity_id.clone()).or_default();
        self.pages.insert(entity_id, rows);
        self
    }

    /// How many times a read scope was asked for.
    pub(crate) fn scope_reads(&self) -> usize {
        self.scope_reads.load(Ordering::Relaxed)
    }

    /// The entity selection each identifier listing ran under, beside the
    /// contributed entities it exempted, in the order they ran.
    pub(crate) fn listings(&self) -> Vec<(EntitySelection, ContributedEntities)> {
        self.listings.lock().expect("the recording lock is never poisoned").clone()
    }

    /// The same graph with the instances of `entity_id` mixing units within a
    /// period, so that no aggregation of it is answered.
    pub(crate) fn mixing(mut self, entity_id: Identifier) -> StubBroker {
        self.links.entry(entity_id.clone()).or_default();
        self.mixing.insert(entity_id);
        self
    }

    /// The same graph answering every aggregation with `rows`.
    pub(crate) fn aggregating(mut self, rows: Vec<TemporalAggregationRow>) -> StubBroker {
        self.aggregated = rows;
        self
    }

    /// The same graph whose merged instances hold `attribute` in `shapes`.
    pub(crate) fn aggregating_over(mut self, attribute: AttributeName, shapes: impl IntoIterator<Item = RecordedAttributeShape>) -> StubBroker {
        self.merged_shapes.entry(attribute).or_default().extend(shapes);
        self
    }

    /// The same graph having recorded `attribute` in `shapes` somewhere.
    pub(crate) fn recording(mut self, attribute: AttributeName, shapes: impl IntoIterator<Item = RecordedAttributeShape>) -> StubBroker {
        self.recorded_shapes.entry(attribute).or_default().extend(shapes);
        self
    }

    /// The rows the sources answered with that merged aggregations were handed,
    /// in the order they were handed them.
    pub(crate) fn merged_answers(&self) -> Vec<TemporalHistoryRow> {
        self.merged_answers.lock().expect("the recording lock is never poisoned").clone()
    }

    /// Each entity a merged aggregation ran for, whether its local part joined,
    /// and the types it was named with, in the order they ran.
    pub(crate) fn merged_entities(&self) -> Vec<(Identifier, LocalPart, Vec<EntityTypeName>)> {
        self.merged_entities.lock().expect("the recording lock is never poisoned").clone()
    }

    /// The same graph with the current state of every entity deleted.
    pub(crate) fn without_current_state(mut self) -> StubBroker {
        self.current_state = CurrentState::Deleted;
        self
    }
}

/// A service whose every port is the same stubbed broker, joining purely
/// against local history.
pub(crate) fn service(broker: StubBroker) -> TemporalService {
    service_over(Arc::new(broker), None)
}

/// A service whose history is the stubbed `broker` and whose non-local half is
/// `remote`.
pub(crate) fn service_over(broker: Arc<StubBroker>, remote: Option<Arc<dyn RemoteTemporalLinkedSource>>) -> TemporalService {
    service_under(broker, remote, limits())
}

/// The bounds a stubbed service runs under unless a test narrows them.
pub(crate) fn limits() -> TemporalServiceLimits {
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
        filter_complexity: filter_complexity_limits(&RequestLimitsConfig::default()),
    }
}

/// The query `params` describe, validated as a retrieval under the temporal
/// Linked Entity extension and the default admission of the test service.
pub(crate) fn admitted(params: TemporalQueryParameters) -> AdmittedTemporalRequest {
    params
        .admit(
            TemporalQueryOperation::Retrieve,
            TemporalJoin::Extended,
            FilterAdmission {
                complexity: filter_complexity_limits(&RequestLimitsConfig::default()),
                language_targeting: LanguageTargeting::Specification,
            },
        )
        .expect("a query validation admits")
}

/// A service whose history is the stubbed `broker`, whose non-local half is
/// `remote`, bounded by `limits`.
pub(crate) fn service_under(broker: Arc<StubBroker>, remote: Option<Arc<dyn RemoteTemporalLinkedSource>>, limits: TemporalServiceLimits) -> TemporalService {
    let reader = Arc::clone(&broker) as Arc<dyn TemporalHistoryReader>;
    service_over_reader(broker, reader, remote, limits)
}

/// A service whose history is read through `reader`, every other port of it
/// an empty stubbed broker.
pub(crate) fn service_reading(reader: Arc<dyn TemporalHistoryReader>) -> TemporalService {
    service_reading_under(reader, limits())
}

/// A service whose history is read through `reader`, bounded by `limits`,
/// every other port of it an empty stubbed broker.
pub(crate) fn service_reading_under(reader: Arc<dyn TemporalHistoryReader>, limits: TemporalServiceLimits) -> TemporalService {
    service_over_reader(Arc::new(StubBroker::new([])), reader, None, limits)
}

/// A service reading and writing current state through `entities`, every
/// other port of it an empty stubbed broker.
pub(crate) fn service_over_entities<E: EntitySnapshotReader + ContextCommitter>(entities: Arc<E>) -> TemporalService {
    let broker = Arc::new(StubBroker::new([]));
    TemporalService::new(
        TemporalServicePorts {
            entity_snapshots: Arc::clone(&entities) as Arc<dyn EntitySnapshotReader>,
            reader: Arc::clone(&broker) as Arc<dyn TemporalHistoryReader>,
            version_reader: Arc::clone(&broker) as Arc<dyn HeldVersionReader>,
            mutation_barrier: Arc::clone(&broker) as Arc<dyn TemporalMutationBarrier>,
            mutator: Arc::clone(&broker) as Arc<dyn TemporalMutator>,
            captured_history: Arc::clone(&broker) as Arc<dyn CapturedHistory>,
            writes: entities as Arc<dyn ContextCommitter>,
            retry_delay: broker as Arc<dyn RetryDelay>,
        },
        TemporalWriteAdmission::new(
            JsonLdEngine::builder().allow_remote(false).build().expect("build engine"),
            payload_budget(&RequestLimitsConfig::default()),
        ),
        Arc::new(ChangeNotifier::new(None, SubscriptionMatching::Absent)),
        limits(),
        None,
        TemporalJoin::Extended,
    )
}

/// A service whose history is read through `reader` and whose every other
/// port is `broker`.
fn service_over_reader(
    broker: Arc<StubBroker>,
    reader: Arc<dyn TemporalHistoryReader>,
    remote: Option<Arc<dyn RemoteTemporalLinkedSource>>,
    limits: TemporalServiceLimits,
) -> TemporalService {
    TemporalService::new(
        TemporalServicePorts {
            entity_snapshots: Arc::clone(&broker) as Arc<dyn EntitySnapshotReader>,
            reader,
            version_reader: Arc::clone(&broker) as Arc<dyn HeldVersionReader>,
            mutation_barrier: Arc::clone(&broker) as Arc<dyn TemporalMutationBarrier>,
            mutator: Arc::clone(&broker) as Arc<dyn TemporalMutator>,
            captured_history: Arc::clone(&broker) as Arc<dyn CapturedHistory>,
            writes: Arc::clone(&broker) as Arc<dyn ContextCommitter>,
            retry_delay: broker as Arc<dyn RetryDelay>,
        },
        TemporalWriteAdmission::new(
            JsonLdEngine::builder().allow_remote(false).build().expect("build engine"),
            payload_budget(&RequestLimitsConfig::default()),
        ),
        Arc::new(ChangeNotifier::new(None, SubscriptionMatching::Absent)),
        limits,
        remote,
        TemporalJoin::Extended,
    )
}

/// The stubbed broker's commits never lose, so it never waits between attempts.
#[async_trait]
impl RetryDelay for StubBroker {
    async fn wait(&self, _delay: Duration) {}
}
