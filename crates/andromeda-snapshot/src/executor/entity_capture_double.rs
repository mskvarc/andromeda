//! A broker holding a few Sensors and Rooms and the sources registered for the
//! Rooms, for the tests of what the capture of an entity query asks of them and
//! records.
//!
//! Every port such a capture never reaches panics, so a test that reaches one
//! says so.

use crate::{
    executor::{SnapshotExecutor, capture_sources::SnapshotCaptureSources, temporal_double::judging},
    store_double::{ClaimHold, StoreDouble},
};
use andromeda_configuration::schema::{
    federation::{FederationConfig, query::SplitEntitiesDefault},
    request_limits::RequestLimitsConfig,
};
use andromeda_context_commit::{
    atomic_write::AtomicWrite,
    commit_replay::CommitReplay,
    committer::{CommitFuture, ContextCommitter},
    registration_fence::RegistrationFence,
    store_instant::StoreInstant,
    write_outcome::WriteOutcome,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{
    configured_policy::{filter_complexity_limits, geometry_census_limits},
    entity_snapshot::EntitySnapshot,
    error::EntityError,
    port::{
        asked_part::AskedPart,
        entity_snapshot_reader::EntitySnapshotReader,
        linked_target::{LinkedTarget, ListedTargets, TargetListing},
        page_heads::{EntryStream, PageHead, PageHeads, StoredRow},
        query::{EntityQueryStore, PageOutcome},
        retrieved_entity::RetrievedEntity,
        retrieved_entity_reader::RetrievedEntityReader,
        split_target::{SplitTarget, TargetAnswers},
        stored_entry::StoredEntry,
        target_coverage::TargetCoverage,
        target_reader::TargetReader,
    },
    query::{EntityQueryService, remote_linked::RemoteLinkedEntitySource},
    spatial_acceleration::SpatialAcceleration,
};
use andromeda_federation::{
    FederationService,
    federation_settings::FederationSettings,
    local_entity_type::LocalEntityTypeResolver,
    local_source::LocalSource,
    operation_answers::is_within_operation,
    outcome::ForwardedEntities,
    split_entities::{SplitEntities, resolve_split_entities},
};
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_linked_retrieval::{held::HeldIdentifiers, source::RemoteResolution};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{
    context_source_alias::ContextSourceAlias,
    entity_type_name::EntityTypeName,
    identifier::Identifier,
    time::system_instant::SystemInstant,
};
use andromeda_ngsi_ld_model::{
    csource_change_revision::CsourceChangeRevision,
    entity_system_times::EntitySystemTimes,
    notification::SysAttrsSnapshot,
    registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode},
    snapshot::{Snapshot, SnapshotPriority, SnapshotStatus},
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    cursor::PageCursor,
    entity::compiled::CompiledEntityQuery,
    filter::{language_targeting::LanguageTargeting, reading::source_held_targets::TargetHolders},
    geo::{admission::GeoQueryAdmission, near_distance_band::NearDistanceBand, read_through::ReadThrough},
    page_window::{PageStart, PageWindow},
    projection::{instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes},
};
use andromeda_ngsi_ld_representation::{attribute_nesting::AttributeNestingLimit, linked_resolution_failure::LinkedResolutionFailure};
use andromeda_registration::{
    error::RegistrationError,
    registration_census::RegistrationCensus,
    store::{
        forwarding_outcome::ForwardingOutcome,
        preselect::RegistrationPreselect,
        registration_directory::RegistrationDirectory,
        registration_routing::RegistrationRouting,
    },
};
use andromeda_tenancy::{context_source_alias::ContextSourceAliases, tenant_ref::TenantRef};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::{StreamExt, future::BoxFuture, stream};
use sonic_rs::json;
use std::{
    collections::HashMap,
    num::{NonZeroU32, NonZeroUsize},
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// How many entities one local page of the capture holds.
const PAGE: usize = 2;

/// The broker and the sources its Rooms are asked of.
#[derive(Debug)]
pub(super) struct CapturedBroker {
    /// The entities stored here, the Sensors in the order of their identifiers.
    pub(super) stored: Vec<EntityState>,
    /// What the sources hold of the Rooms.
    pub(super) at_sources: Vec<EntityState>,
    /// What the sources are registered for.
    pub(super) coverage: TargetCoverage,
    /// The most Rooms one query asks for.
    pub(super) limit: NonZeroU32,
    /// What the sources leave unanswered.
    pub(super) failures: Vec<LinkedResolutionFailure>,
    /// The Rooms each request asked for.
    pub(super) asked: Mutex<Vec<Vec<String>>>,
    /// Whether every request was made within an operation.
    pub(super) asked_within_operation: AtomicBool,
    /// The entities each write stored in the branch.
    pub(super) written: Mutex<Vec<Vec<String>>>,
}

/// The panic of a port no test reaches.
fn unreached(method: &str) -> ! {
    panic!("{method} is not reached by the capture of an entity query")
}

/// The entity `id` of `entity_type` holding `attributes`, expanded members by the
/// term of the default context.
pub(super) fn entity(id: &str, entity_type: &str, attributes: &[(&str, sonic_rs::Value)]) -> EntityState {
    let term = |name: &str| format!("https://uri.etsi.org/ngsi-ld/default-context/{name}");
    let mut document = json!({"@id": id, "@type": [term(entity_type)]});
    for (name, instance) in attributes {
        document[term(name).as_str()] = json!([instance.clone()]);
    }
    let mut state = EntityState::from_slice(&sonic_rs::to_vec(&json!([document])).expect("JSON")).expect("a stored state");
    state.stamp_attribute_instants(None, SystemInstant::new(DateTime::<Utc>::UNIX_EPOCH));
    state
}

/// A Snapshot being prepared, which the executor of a query never asks for.
fn preparing() -> Snapshot {
    let now = Utc::now();
    Snapshot::builder()
        .id("urn:ngsi-ld:Snapshot:1".parse().expect("an identifier"))
        .snapshot_priority(SnapshotPriority::default())
        .status(SnapshotStatus::Preparing)
        .created_at(now)
        .modified_at(now)
        .expires_at(now)
        .build()
}

/// `state` as a source answers with it.
fn received(state: EntityState) -> ReceivedState {
    ReceivedState {
        state,
        system_times: EntitySystemTimes::default(),
        linked: Vec::new(),
    }
}

/// What a source answers with `entities`.
pub(super) fn answered(entities: Vec<EntityState>) -> ForwardedEntities {
    ForwardedEntities {
        registration_id: Some("urn:ngsi-ld:ContextSourceRegistration:1".parse().expect("an identifier")),
        mode: ForwardingMode::Inclusive,
        information: Arc::default(),
        entities: entities.into_iter().map(received).collect(),
        warnings: Vec::new(),
        linked_map: None,
    }
}

impl CapturedBroker {
    /// The executor capturing what `broker` holds, a page of two entities at a
    /// time.
    pub(super) fn executor(broker: &Arc<CapturedBroker>) -> SnapshotExecutor {
        let engine = || JsonLdEngine::builder().allow_remote(false).build().expect("build engine");
        let limits = RequestLimitsConfig::default();
        let entity_query = EntityQueryService::builder()
            .retrieved_entities(Arc::clone(broker) as Arc<dyn RetrievedEntityReader>)
            .query_store(Arc::clone(broker) as Arc<dyn EntityQueryStore>)
            .engine(engine())
            .spatial(SpatialAcceleration::StoreVerified)
            .tenant(TenantRef::UnnamedDefault)
            .remote_linked(Some(Arc::clone(broker) as Arc<dyn RemoteLinkedEntitySource>))
            .geo_admission(GeoQueryAdmission::new(geometry_census_limits(&limits), NearDistanceBand::Refused))
            .language_targeting(LanguageTargeting::Specification)
            .filter_complexity(filter_complexity_limits(&limits))
            .build();
        let forwarding = FederationService::new(
            Arc::clone(broker) as Arc<dyn RegistrationDirectory>,
            Arc::clone(broker) as Arc<dyn RegistrationRouting>,
            RegistrationCensus::new(0),
            Arc::clone(broker) as Arc<dyn LocalEntityTypeResolver>,
            engine(),
            LocalSource::new(
                ContextSourceAliases::new(ContextSourceAlias::new("andromeda-test").expect("a valid alias")),
                TenantRef::UnnamedDefault,
            ),
            &FederationSettings::configured(FederationConfig::default(), &limits).expect("the settings hold"),
        )
        .expect("the federation service builds");
        SnapshotExecutor::new(
            SnapshotCaptureSources {
                live_target: ContextTarget::Live,
                entity_query: Arc::new(entity_query),
                temporal: Arc::new(judging([])),
                forwarding: Arc::new(forwarding),
            },
            Arc::new(StoreDouble::new(preparing(), ClaimHold::Held)),
            Arc::clone(broker) as Arc<dyn ContextCommitter>,
            Arc::clone(broker) as Arc<dyn EntitySnapshotReader>,
            PAGE,
            AttributeNestingLimit::new(NonZeroUsize::new(4).expect("a positive limit")),
            Duration::from_secs(60),
        )
    }

    /// The Rooms each request asked the sources for.
    pub(super) fn asked(&self) -> Vec<Vec<String>> {
        self.asked.lock().expect("the log is not poisoned").clone()
    }

    /// The entities each write stored.
    pub(super) fn written(&self) -> Vec<Vec<String>> {
        self.written.lock().expect("the log is not poisoned").clone()
    }

    /// `state` as the store reads it back.
    fn read(state: &EntityState) -> RetrievedEntity {
        let epoch = DateTime::<Utc>::UNIX_EPOCH;
        RetrievedEntity {
            state: Arc::new(state.clone()),
            sys_attrs: SysAttrsSnapshot {
                created_at: epoch,
                modified_at: epoch,
                expires_at: None,
            },
        }
    }
}

#[async_trait]
impl RetrievedEntityReader for CapturedBroker {
    async fn get_batch(&self, _target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, RetrievedEntity>, EntityError> {
        let named = self.stored.iter().filter(|state| ids.contains(state.id()));
        Ok(named.map(|state| (state.id().clone(), CapturedBroker::read(state))).collect())
    }

    async fn get_with_sys_attrs(
        &self,
        _target: &ContextTarget,
        _id: &Identifier,
        _returned: &ReturnedAttributes<'_>,
        _instance_times: InstanceSystemTimes,
    ) -> Result<Option<RetrievedEntity>, EntityError> {
        unreached("get_with_sys_attrs")
    }
}

#[async_trait]
impl EntityQueryStore for CapturedBroker {
    /// Every Sensor of the window, whatever the query filters by.
    async fn query_heads(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        window: &PageWindow,
        _count: CountPolicy,
    ) -> Result<PageHeads, EntityError> {
        let after = match &window.start {
            PageStart::Cursor(None) => None,
            PageStart::Cursor(Some(PageCursor::After(last))) => Some(last.clone()),
            PageStart::Cursor(Some(PageCursor::Before(_) | PageCursor::End)) | PageStart::Offset(_) => unreached("another window"),
        };
        let sensors = self.stored.iter().map(EntityState::id).filter(|id| id.as_str().starts_with("urn:s:"));
        let left = sensors.filter(|id| after.as_ref().is_none_or(|after| id.as_str() > after.as_str()));
        Ok(PageHeads {
            heads: left
                .take(window.limit as usize)
                .map(|id| PageHead {
                    id: id.clone(),
                    row: StoredRow::new(0),
                })
                .collect(),
            total_count: None,
            read_through: ReadThrough::EveryMatch,
        })
    }

    async fn entities_of_heads(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        heads: &[PageHead],
        _instance_times: InstanceSystemTimes,
    ) -> Result<EntryStream, EntityError> {
        let read = heads.iter().filter_map(|head| self.stored.iter().find(|state| *state.id() == head.id));
        let rows: Vec<Result<StoredEntry<RetrievedEntity>, EntityError>> = read.map(|state| Ok(StoredEntry::Read(CapturedBroker::read(state)))).collect();
        Ok(stream::iter(rows).boxed())
    }

    async fn query_page(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _window: &PageWindow,
        _count: CountPolicy,
        _instance_times: InstanceSystemTimes,
    ) -> Result<PageOutcome, EntityError> {
        unreached("query_page")
    }

    async fn query_ids(&self, _target: &ContextTarget, _compiled: &CompiledEntityQuery, _window: &PageWindow) -> Result<Vec<Identifier>, EntityError> {
        unreached("query_ids")
    }

    /// Every Room stored here.
    async fn linked_targets(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _listing: &TargetListing<'_>,
    ) -> Result<ListedTargets, EntityError> {
        let rooms = self.stored.iter().filter(|state| state.id().as_str().starts_with("urn:r:"));
        Ok(ListedTargets {
            targets: rooms
                .map(|state| LinkedTarget {
                    id: state.id().clone(),
                    types: state.types().to_vec(),
                    holders: TargetHolders::StoreAndSources,
                })
                .collect(),
            continues_from: None,
        })
    }
}

#[async_trait]
impl RemoteLinkedEntitySource for CapturedBroker {
    async fn fetch_linked(
        &self,
        _id: &Identifier,
        _types: &[EntityTypeName],
        _remaining_depth: NonZeroU32,
        _held: HeldIdentifiers<'_>,
        _context: &ContextSpec,
    ) -> Result<RemoteResolution<ReceivedState>, EntityError> {
        unreached("fetch_linked")
    }

    fn concurrency(&self) -> NonZeroUsize {
        NonZeroUsize::MIN
    }

    fn reaches_sources(&self) -> bool {
        true
    }

    fn split_entities(&self, explicit: Option<bool>) -> SplitEntities {
        resolve_split_entities(SplitEntitiesDefault::Complete, explicit)
    }

    fn target_limit(&self) -> NonZeroU32 {
        self.limit
    }

    async fn coverage(&self, _types: &[EntityTypeName]) -> Result<TargetCoverage, EntityError> {
        Ok(self.coverage.clone())
    }

    async fn fetch_targets(&self, _targets: &[LinkedTarget]) -> Result<RemoteResolution<ReceivedState>, EntityError> {
        unreached("fetch_targets")
    }

    async fn fetch_parts(&self, targets: &[&SplitTarget], _reader: TargetReader) -> Result<TargetAnswers, EntityError> {
        self.asked_within_operation.fetch_and(is_within_operation(), Ordering::Relaxed);
        self.asked
            .lock()
            .expect("the log is not poisoned")
            .push(targets.iter().map(|target| target.id.to_string()).collect());
        let asked = |target: &&SplitTarget| AskedPart {
            id: target.id.clone(),
            registration: "urn:ngsi-ld:ContextSourceRegistration:1".parse().expect("an identifier"),
            mode: ForwardingMode::Inclusive,
            information: self.coverage.holding.iter().flat_map(|source| source.information.clone()).collect(),
            types: target.types.as_slice().into(),
            state: self.at_sources.iter().find(|state| *state.id() == target.id).cloned().map(received),
        };
        Ok(TargetAnswers {
            parts: targets.iter().map(asked).collect(),
            failures: self.failures.clone(),
        })
    }
}

impl ContextCommitter for CapturedBroker {
    fn commit(&self, _target: &ContextTarget, accepted_at: SystemInstant, writes: Vec<AtomicWrite>, _fence: RegistrationFence) -> CommitFuture<'_> {
        self.written
            .lock()
            .expect("the log is not poisoned")
            .push(writes.iter().map(|write| write.entity_id.to_string()).collect());
        Box::pin(async move { Ok(writes.iter().map(|_| WriteOutcome::Created(StoreInstant::new(accepted_at.get()))).collect()) })
    }

    fn commit_enqueued(&self, _accepted_at: SystemInstant, _writes: Vec<AtomicWrite>, _fence: RegistrationFence) -> CommitFuture<'_> {
        unreached("commit_enqueued")
    }

    fn commit_replayed(&self, _target: &ContextTarget, _replay: CommitReplay, _writes: Vec<AtomicWrite>) -> CommitFuture<'_> {
        unreached("commit_replayed")
    }
}

#[async_trait]
impl EntitySnapshotReader for CapturedBroker {
    async fn get_snapshot(&self, _target: &ContextTarget, _id: &Identifier) -> Result<Option<EntitySnapshot>, EntityError> {
        unreached("get_snapshot")
    }

    async fn get_snapshot_batch(&self, _target: &ContextTarget, _ids: &[Identifier]) -> Result<HashMap<Identifier, EntitySnapshot>, EntityError> {
        unreached("get_snapshot_batch")
    }
}

#[async_trait]
impl RegistrationDirectory for CapturedBroker {
    async fn get(&self, _id: &Identifier) -> Result<Option<ContextSourceRegistration>, RegistrationError> {
        unreached("get")
    }

    async fn get_active(&self, _ids: &[Identifier]) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        unreached("get_active")
    }

    async fn find_all_active(&self, _after: Option<&Identifier>, _limit: u32) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        unreached("find_all_active")
    }
}

#[async_trait]
impl RegistrationRouting for CapturedBroker {
    async fn find_matching(&self, _preselect: &RegistrationPreselect<'_>) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        unreached("find_matching")
    }

    async fn find_matching_identifiers(
        &self,
        _preselect: &RegistrationPreselect<'_>,
        _modified_since: Option<DateTime<Utc>>,
    ) -> Result<Vec<Identifier>, RegistrationError> {
        unreached("find_matching_identifiers")
    }

    async fn committed_revision(&self) -> Result<CsourceChangeRevision, RegistrationError> {
        unreached("committed_revision")
    }

    async fn record_forwarding_outcome(&self, _id: &Identifier, _outcome: ForwardingOutcome, _at: DateTime<Utc>) -> Result<(), RegistrationError> {
        unreached("record_forwarding_outcome")
    }
}

impl LocalEntityTypeResolver for CapturedBroker {
    fn local_entity_types<'resolver>(
        &'resolver self,
        _target: &'resolver ContextTarget,
        _id: &'resolver Identifier,
    ) -> BoxFuture<'resolver, Vec<EntityTypeName>> {
        unreached("local_entity_types")
    }

    fn types_of_entities<'resolver>(
        &'resolver self,
        _target: &'resolver ContextTarget,
        _ids: &'resolver [Identifier],
    ) -> BoxFuture<'resolver, HashMap<Identifier, Vec<EntityTypeName>>> {
        unreached("types_of_entities")
    }
}
