//! Clause 5.7.1 retrieval and clause 5.7.2 query over a store holding one
//! entity.
//!
//! The store answers the one read a retrieval or a query page makes, the
//! state together with its system times, and refuses every other, so a read
//! path that reached for a second read fails here.

use crate::{
    configured_policy::{filter_complexity_limits, geometry_census_limits},
    error::EntityError,
    port::{
        linked_target::{ListedTargets, TargetListing},
        page_heads::{EntryStream, PageHead, PageHeads, StoredRow},
        query::{EntityQueryStore, PageOutcome, PageRead},
        retrieved_entity::RetrievedEntity,
        retrieved_entity_reader::RetrievedEntityReader,
        stored_entry::StoredEntry,
    },
    query::{
        EntityQueryService,
        answer_list::AnswerList,
        entity_versions::{VersionRead, held_version},
        local_read::{LocalRead, MemberDatasets},
        retrieval::RetrievalNarrowing,
    },
    spatial_acceleration::SpatialAcceleration,
};
use andromeda_configuration::schema::request_limits::RequestLimitsConfig;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{entity::Entity, notification::SysAttrsSnapshot};
use andromeda_ngsi_ld_query::{
    candidate_filters::CandidateFilters,
    count_policy::CountPolicy,
    dataset_selector::DatasetFilter,
    entity::compiled::CompiledEntityQuery,
    filter::language_targeting::LanguageTargeting,
    geo::{admission::GeoQueryAdmission, near_distance_band::NearDistanceBand, read_through::ReadThrough},
    page_window::PageWindow,
    projection::{
        expanded_projection::ExpandedProjection,
        expanded_projection_term::ExpandedProjectionTerm,
        instance_system_times::InstanceSystemTimes,
        projected_members::ProjectedMembers,
        returned_attributes::ReturnedAttributes,
    },
    type_selection::TypeSelection,
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_ngsi_ld_request::query::entity::{operation::EntityQueryOperation, parameters::EntityQueryParameters};
use andromeda_tenancy::tenant_ref::TenantRef;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::{StreamExt, TryStreamExt, stream};
use iri_rs::IriBuf;
use sonic_rs::json;
use std::{
    collections::HashMap,
    slice::from_ref,
    sync::{Arc, Mutex},
};

const VEHICLE: &str = "urn:ngsi-ld:Vehicle:1";

/// A store holding one entity and answering only the retrieval read.
struct RetrievalStore {
    retrieved: RetrievedEntity,
    /// How each read, in order, was asked to read the instances' own system
    /// times.
    instance_times: Mutex<Vec<InstanceSystemTimes>>,
}

impl RetrievalStore {
    /// Note that a read was asked to read the instances' own system times as
    /// `instance_times`.
    fn note(&self, instance_times: InstanceSystemTimes) {
        self.instance_times.lock().expect("an unpoisoned record").push(instance_times);
    }
}

/// The failure a read other than the retrieval read reports.
fn unexpected(method: &str) -> EntityError {
    panic!("RetrievalStore::{method}: a retrieval reads the state and its system times in one read")
}

#[async_trait]
impl RetrievedEntityReader for RetrievalStore {
    async fn get_batch(&self, _target: &ContextTarget, _ids: &[Identifier]) -> Result<HashMap<Identifier, RetrievedEntity>, EntityError> {
        Err(unexpected("get_batch"))
    }

    async fn get_with_sys_attrs(
        &self,
        _target: &ContextTarget,
        id: &Identifier,
        _returned: &ReturnedAttributes<'_>,
        instance_times: InstanceSystemTimes,
    ) -> Result<Option<RetrievedEntity>, EntityError> {
        self.note(instance_times);
        Ok((self.retrieved.state.id() == id).then(|| self.retrieved.clone()))
    }
}

#[async_trait]
impl EntityQueryStore for RetrievalStore {
    async fn query_heads(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _window: &PageWindow,
        _count: CountPolicy,
    ) -> Result<PageHeads, EntityError> {
        Ok(PageHeads {
            heads: vec![PageHead {
                id: self.retrieved.state.id().clone(),
                row: StoredRow::new(0),
            }],
            total_count: None,
            read_through: ReadThrough::EveryMatch,
        })
    }

    async fn entities_of_heads(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        heads: &[PageHead],
        instance_times: InstanceSystemTimes,
    ) -> Result<EntryStream, EntityError> {
        self.note(instance_times);
        let entries: Vec<_> = heads.iter().map(|_| Ok(StoredEntry::Read(self.retrieved.clone()))).collect();
        Ok(stream::iter(entries).boxed())
    }

    async fn query_page(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
        instance_times: InstanceSystemTimes,
    ) -> Result<PageOutcome, EntityError> {
        let heads = self.query_heads(target, compiled, &window.with_lookahead(), count).await?;
        PageRead::of_heads(self, target, compiled, window, heads, instance_times)
            .await
            .map(PageOutcome::Settled)
    }

    async fn query_ids(&self, _target: &ContextTarget, _compiled: &CompiledEntityQuery, _window: &PageWindow) -> Result<Vec<Identifier>, EntityError> {
        Err(unexpected("query_ids"))
    }

    async fn linked_targets(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _listing: &TargetListing<'_>,
    ) -> Result<ListedTargets, EntityError> {
        Err(unexpected("linked_targets"))
    }
}

fn instant(text: &str) -> DateTime<Utc> {
    text.parse().expect("an RFC 3339 instant")
}

fn sys_attrs() -> SysAttrsSnapshot {
    SysAttrsSnapshot {
        created_at: instant("2026-01-01T00:00:00Z"),
        modified_at: instant("2026-02-01T00:00:00Z"),
        expires_at: None,
    }
}

/// A Vehicle in `/Madrid` with a `speed` and a `name`.
fn vehicle() -> sonic_rs::Value {
    json!([{
        "@id": VEHICLE,
        "@type": ["https://example.com/Vehicle"],
        "https://uri.etsi.org/ngsi-ld/scope": [{"@value": "/Madrid"}],
        "https://example.com/speed": [{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 80}]}],
        "https://example.com/name": [{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": "Bus"}]}]
    }])
}

/// A service whose store holds the Vehicle of `vehicle`.
fn service() -> EntityQueryService {
    service_holding(&vehicle())
}

/// A service whose store holds the one expanded entity `document`.
fn service_holding(document: &sonic_rs::Value) -> EntityQueryService {
    service_over(&store_holding(document))
}

/// A store holding the one expanded entity `document`.
fn store_holding(document: &sonic_rs::Value) -> Arc<RetrievalStore> {
    let state = EntityState::from_slice(&sonic_rs::to_vec(document).expect("JSON")).expect("a stored state");
    Arc::new(RetrievalStore {
        retrieved: RetrievedEntity {
            state: Arc::new(state),
            sys_attrs: sys_attrs(),
        },
        instance_times: Mutex::new(Vec::new()),
    })
}

/// A service reading through `store`.
fn service_over(store: &Arc<RetrievalStore>) -> EntityQueryService {
    EntityQueryService::builder()
        .retrieved_entities(Arc::clone(store) as Arc<dyn RetrievedEntityReader>)
        .query_store(Arc::clone(store) as Arc<dyn EntityQueryStore>)
        .engine(JsonLdEngine::builder().allow_remote(false).build().expect("build engine"))
        .spatial(SpatialAcceleration::StoreVerified)
        .tenant(TenantRef::UnnamedDefault)
        .remote_linked(None)
        .geo_admission(GeoQueryAdmission::new(
            geometry_census_limits(&RequestLimitsConfig::default()),
            NearDistanceBand::Refused,
        ))
        .language_targeting(LanguageTargeting::Specification)
        .filter_complexity(filter_complexity_limits(&RequestLimitsConfig::default()))
        .build()
}

fn context() -> ContextSpec {
    ContextSpec::from_body(
        JsonLiteral::admit(
            &json!({
                "Vehicle": "https://example.com/Vehicle",
                "speed": "https://example.com/speed",
                "name": "https://example.com/name",
                "brand": "https://example.com/brand"
            })
            .to_string(),
        )
        .expect("an admissible literal"),
    )
}

fn id(value: &str) -> Identifier {
    value.parse().expect("a valid identifier")
}

/// The IRI the test context expands `name` to.
fn iri(name: &str) -> IriBuf {
    IriBuf::new(format!("https://example.com/{name}")).expect("a valid IRI")
}

/// The retrieval of the entity as `list` answers it, whatever its type.
const fn narrowing(list: AnswerList<'_>) -> RetrievalNarrowing<'_> {
    RetrievalNarrowing {
        entity_type: None,
        list,
        instance_times: InstanceSystemTimes::Needed,
    }
}

/// Retrieve `id` (clause 5.7.1) from the one-entity store, narrowed to what
/// the request selected and compacted under the test context.
async fn compacted_retrieval(id: &Identifier, narrowing: &RetrievalNarrowing<'_>, sys_attrs: SysAttrsInclusion) -> Result<Entity, EntityError> {
    let service = service();
    let context = context();
    let held = service.read_held(&ContextTarget::Live, id, narrowing, &context).await?;
    let read = VersionRead {
        id_override: Some(id),
        sys_attrs,
        dataset_ids: &[],
    };
    let mut entities = service.compact_versions(from_ref(&held), &read, &context).await?;
    entities.pop().ok_or_else(|| EntityError::not_found(id))
}

async fn retrieve(narrowing: &RetrievalNarrowing<'_>) -> Result<Entity, EntityError> {
    compacted_retrieval(&id(VEHICLE), narrowing, SysAttrsInclusion::Strip).await
}

/// Retrieve the Vehicle listing `attrs`.
async fn retrieve_listing(attrs: &[&str]) -> Result<Entity, EntityError> {
    let attrs: Vec<IriBuf> = attrs.iter().map(|name| iri(name)).collect();
    let projection = ExpandedProjection::default();
    let list = AnswerList::new(&projection, &attrs, &ProjectedMembers::Unconditional, &DatasetFilter::Unfiltered);
    retrieve(&narrowing(list)).await
}

/// Retrieve the Vehicle picking `terms`.
async fn retrieve_picking(terms: Vec<ExpandedProjectionTerm>) -> Result<Entity, EntityError> {
    let projection = ExpandedProjection::builder().pick(terms).build();
    let members = ProjectedMembers::of(&projection);
    retrieve(&narrowing(AnswerList::new(&projection, &[], &members, &DatasetFilter::Unfiltered))).await
}

/// The entity's attribute names, sorted: JSON object member order is not
/// significant (IETF RFC 8259 section 4).
fn attribute_names(entity: &Entity) -> Vec<&str> {
    let mut names: Vec<&str> = entity.attrs.keys().map(AttributeName::as_str).collect();
    names.sort_unstable();
    names
}

/// Clause 4.22: an Entity past its `expiresAt` is invalid, so a retrieval
/// finds nothing while the store still holds it.
#[tokio::test]
async fn an_entity_past_its_expiry_is_not_found() {
    let service = service_holding(&json!([{
        "@id": VEHICLE,
        "@type": ["https://example.com/Vehicle"],
        "https://uri.etsi.org/ngsi-ld/expiresAt": [{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": "2000-01-01T00:00:00Z"}],
        "https://example.com/speed": [{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 80}]}]
    }]));
    let held = service
        .read_held(&ContextTarget::Live, &id(VEHICLE), &narrowing(AnswerList::UNRESTRICTED), &context())
        .await;
    assert!(
        matches!(&held, Err(EntityError::NotFound { identifier }) if *identifier == id(VEHICLE)),
        "{held:?}"
    );
}

/// Clause 4.8, design defect 9.7: the entity-level `createdAt` and
/// `modifiedAt` come from the read that returned the state.
#[tokio::test]
async fn a_retrieval_with_sys_attrs_carries_the_times_read_with_the_state() {
    let entity = compacted_retrieval(&id(VEHICLE), &narrowing(AnswerList::UNRESTRICTED), SysAttrsInclusion::Include)
        .await
        .expect("retrieved");
    pretty_assertions::assert_eq!(entity.created_at, Some(instant("2026-01-01T00:00:00Z")));
    pretty_assertions::assert_eq!(entity.modified_at, Some(instant("2026-02-01T00:00:00Z")));
}

/// Table 5.2.14-1: without `sysAttrs` the entity carries no system times.
#[tokio::test]
async fn a_retrieval_without_sys_attrs_carries_no_entity_times() {
    let entity = retrieve(&narrowing(AnswerList::UNRESTRICTED)).await.expect("retrieved");
    assert!(entity.created_at.is_none());
    assert!(entity.modified_at.is_none());
    pretty_assertions::assert_eq!(attribute_names(&entity), vec!["name", "speed"]);
}

/// Clause 5.7.2 `attrs`: the entity keeps the named attribute, compacted
/// under the request context, and, as "a synonym for the pick parameter,
/// except that id, type, scope are not allowed" (Table 6.5.3.1-1), loses its
/// `scope`.
#[tokio::test]
async fn attrs_narrow_the_retrieved_entity_to_the_named_attributes() {
    let entity = retrieve_listing(&["speed"]).await.expect("retrieved");
    pretty_assertions::assert_eq!(attribute_names(&entity), vec!["speed"]);
    assert!(entity.scope.is_none());
}

/// Clause 5.7.1.4: `attrs` naming none of the entity's attributes is
/// `ResourceNotFound`.
#[tokio::test]
async fn attrs_naming_no_attribute_of_the_entity_is_not_found() {
    let error = retrieve_listing(&["brand"]).await.expect_err("not found");
    assert!(matches!(error, EntityError::NotFound { .. }), "{error}");
}

/// Clause 5.7.1.4 raises `ResourceNotFound` only for an `attrs` list: a pick
/// keeping only `id` leaves an entity with no attribute, and that entity is
/// still the answer.
#[tokio::test]
async fn a_pick_keeping_only_the_id_answers_with_an_entity_without_attributes() {
    let entity = retrieve_picking(vec![ExpandedProjectionTerm::Id]).await.expect("retrieved");
    assert!(!entity.has_attribute_members());
    assert!(entity.scope.is_none(), "a pick not naming scope drops it");
}

/// Clause 4.21 with clause 5.7.1.5: a pick naming nothing the entity has
/// leaves nothing to answer with.
#[tokio::test]
async fn a_pick_naming_nothing_the_entity_has_is_not_found() {
    let brand = ExpandedProjectionTerm::Attribute {
        iri: iri("brand"),
        linked: Vec::new(),
    };
    let error = retrieve_picking(vec![brand]).await.expect_err("not found");
    assert!(matches!(error, EntityError::NotFound { .. }), "{error}");
}

/// Clause 5.7.1.4: an entity whose types fall outside the `type` selector is
/// not the target.
#[tokio::test]
async fn an_entity_outside_the_type_selector_is_not_found() {
    let building = TypeSelection::single("Building".parse().expect("a valid type name"));
    let outside = RetrievalNarrowing {
        entity_type: Some(&building),
        ..narrowing(AnswerList::UNRESTRICTED)
    };
    let error = retrieve(&outside).await.expect_err("not found");
    assert!(matches!(error, EntityError::NotFound { .. }), "{error}");

    let vehicle = TypeSelection::single("Vehicle".parse().expect("a valid type name"));
    let inside = RetrievalNarrowing {
        entity_type: Some(&vehicle),
        ..narrowing(AnswerList::UNRESTRICTED)
    };
    retrieve(&inside).await.expect("the entity carries the selected type");
}

/// Clause 5.7.1.4: an identifier the store does not hold is not found.
#[tokio::test]
async fn an_entity_the_store_does_not_hold_is_not_found() {
    let error = compacted_retrieval(&id("urn:ngsi-ld:Vehicle:2"), &narrowing(AnswerList::UNRESTRICTED), SysAttrsInclusion::Strip)
        .await
        .expect_err("not found");
    assert!(matches!(error, EntityError::NotFound { .. }), "{error}");
}

/// A clause 5.7.2 query over the one-entity store, its page compacted as a
/// query response writes it.
async fn query(parameters: &str) -> Vec<Entity> {
    read_page(parameters, CandidateFilters::Applied).await
}

/// The local parts a split query `parameters` gathers from the one-entity
/// store, compacted as a query response writes them.
async fn gathered(parameters: &str) -> Vec<Entity> {
    read_page(parameters, CandidateFilters::Deferred).await
}

/// The page the query `parameters` reads from the one-entity store, held to
/// `filters`, compacted as a query response writes it.
async fn read_page(parameters: &str, filters: CandidateFilters) -> Vec<Entity> {
    let service = service();
    let parameters = serde_urlencoded::from_str::<EntityQueryParameters>(parameters)
        .expect("valid query parameters")
        .admit(EntityQueryOperation::Query, service.filter_admission())
        .expect("a query validation admits");
    let context = context();
    let read = LocalRead {
        query: &parameters,
        context: &context,
        language_targeting: LanguageTargeting::Specification,
        filters,
        instance_times: InstanceSystemTimes::Needed,
        member_datasets: MemberDatasets::Named,
        reached: None,
    };
    let (rows, _) = service
        .query_states(&ContextTarget::Live, read, &PageWindow::offset(20, 0), CountPolicy::Omit)
        .await
        .expect("queried");
    let versions: Vec<_> = rows.into_iter().filter_map(StoredEntry::read).map(held_version).collect();
    let read = VersionRead {
        id_override: None,
        sys_attrs: parameters.parse_options().expect("options").sys_attrs,
        dataset_ids: &[],
    };
    service.compact_versions(&versions, &read, &context).await.expect("compacted")
}

/// Clause 4.8, design defect 9.7: a query page's entity-level `createdAt` and
/// `modifiedAt` come from the page statement that returned the states, not
/// from a second read.
#[tokio::test]
async fn a_query_page_with_sys_attrs_carries_the_times_read_with_each_state() {
    let entities = query("type=Vehicle&options=sysAttrs").await;
    pretty_assertions::assert_eq!(entities.len(), 1);
    pretty_assertions::assert_eq!(entities[0].created_at, Some(instant("2026-01-01T00:00:00Z")));
    pretty_assertions::assert_eq!(entities[0].modified_at, Some(instant("2026-02-01T00:00:00Z")));
}

/// Clause 5.7.2: the Entities of the heads a page keeps arrive one at a time,
/// each already narrowed to the query's `attrs`, read with the instance times
/// the read asked for.
#[tokio::test]
async fn the_page_entries_of_the_kept_heads_are_narrowed_one_by_one() {
    let store = store_holding(&vehicle());
    let service = service_over(&store);
    let parameters = serde_urlencoded::from_str::<EntityQueryParameters>("type=Vehicle&attrs=speed")
        .expect("valid query parameters")
        .admit(EntityQueryOperation::Query, service.filter_admission())
        .expect("a query validation admits");
    let context = context();
    let read = LocalRead {
        query: &parameters,
        context: &context,
        language_targeting: LanguageTargeting::Specification,
        filters: CandidateFilters::Applied,
        instance_times: InstanceSystemTimes::Unneeded,
        member_datasets: MemberDatasets::Named,
        reached: None,
    };
    let compiled = service.compiled_read(read).await.expect("compiled");
    let page = service
        .page_heads(&ContextTarget::Live, &compiled, &PageWindow::offset(20, 0), CountPolicy::Omit)
        .await
        .expect("the heads are read");
    let entries: Vec<_> = service
        .page_entries(&ContextTarget::Live, &compiled, &page.heads, InstanceSystemTimes::Unneeded)
        .await
        .expect("the read starts")
        .try_collect()
        .await
        .expect("the entities are read");
    pretty_assertions::assert_eq!(entries.len(), 1);
    let versions: Vec<_> = entries.into_iter().filter_map(StoredEntry::read).map(held_version).collect();
    let version_read = VersionRead {
        id_override: None,
        sys_attrs: SysAttrsInclusion::Strip,
        dataset_ids: &[],
    };
    let entities = service.compact_versions(&versions, &version_read, &context).await.expect("compacted");
    pretty_assertions::assert_eq!(attribute_names(&entities[0]), vec!["speed"]);
    pretty_assertions::assert_eq!(
        store.instance_times.lock().expect("an unpoisoned record").clone(),
        vec![InstanceSystemTimes::Unneeded]
    );
}

/// Clause 4.3.6.2: the part an auxiliary source is added to is selected by a
/// member it holds in any dataset, and every other read by one in the datasets
/// the query names.
#[tokio::test]
async fn a_part_an_auxiliary_source_is_added_to_is_selected_over_every_dataset() {
    let service = service();
    let parameters = serde_urlencoded::from_str::<EntityQueryParameters>("type=Vehicle&pick=speed&datasetId=urn:ngsi-ld:Dataset:b")
        .expect("valid query parameters")
        .admit(EntityQueryOperation::Query, service.filter_admission())
        .expect("a query validation admits");
    let context = context();
    for (member_datasets, unfiltered) in [(MemberDatasets::Named, false), (MemberDatasets::Every, true)] {
        let read = LocalRead {
            query: &parameters,
            context: &context,
            language_targeting: LanguageTargeting::Specification,
            filters: CandidateFilters::Applied,
            instance_times: InstanceSystemTimes::Needed,
            member_datasets,
            reached: None,
        };
        let selection = &service.compiled_read(read).await.expect("compiled").selection;
        pretty_assertions::assert_eq!(selection.member_datasets == DatasetFilter::Unfiltered, unfiltered, "{member_datasets:?}");
        assert!(selection.projected_members.constrains(), "an entity without the member is left out either way");
    }
}

/// Table 5.2.14-1: without `sysAttrs` a query page carries no system times.
#[tokio::test]
async fn a_query_page_without_sys_attrs_carries_no_entity_times() {
    let entities = query("type=Vehicle").await;
    pretty_assertions::assert_eq!(entities.len(), 1);
    assert!(entities[0].created_at.is_none());
    assert!(entities[0].modified_at.is_none());
    pretty_assertions::assert_eq!(attribute_names(&entities[0]), vec!["name", "speed"]);
}

/// Clause 4.21: a query page holds each entity reduced to what its `pick`
/// keeps.
#[tokio::test]
async fn a_query_page_reduces_each_entity_to_its_pick() {
    let entities = query("type=Vehicle&pick=speed").await;
    pretty_assertions::assert_eq!(attribute_names(&entities[0]), vec!["speed"]);
}

/// Clause 5.7.2.4: a split query reads each local part whole, and clause
/// 5.7.2.5 reduces only the aggregated Entity by the `pick` and `attrs`.
#[tokio::test]
async fn a_gathered_part_is_read_whole_whatever_the_query_picks_or_lists() {
    for parameters in ["type=Vehicle&pick=speed", "type=Vehicle&attrs=speed", "type=Vehicle&omit=name"] {
        let entities = gathered(parameters).await;
        pretty_assertions::assert_eq!(attribute_names(&entities[0]), vec!["name", "speed"], "{parameters}");
    }
}

/// A retrieval and a query page each hand the store the caller's choice of
/// whether the instances' own system times are read.
#[tokio::test]
async fn a_retrieval_and_a_query_page_read_instance_times_as_the_caller_chose() {
    for instance_times in [InstanceSystemTimes::Needed, InstanceSystemTimes::Unneeded] {
        let store = store_holding(&vehicle());
        let service = service_over(&store);
        let context = context();
        let retrieval = RetrievalNarrowing {
            instance_times,
            ..narrowing(AnswerList::UNRESTRICTED)
        };
        service
            .read_held(&ContextTarget::Live, &id(VEHICLE), &retrieval, &context)
            .await
            .expect("the store holds the Vehicle");
        let parameters = serde_urlencoded::from_str::<EntityQueryParameters>("type=Vehicle")
            .expect("valid query parameters")
            .admit(EntityQueryOperation::Query, service.filter_admission())
            .expect("a query validation admits");
        let read = LocalRead {
            query: &parameters,
            context: &context,
            language_targeting: LanguageTargeting::Specification,
            filters: CandidateFilters::Applied,
            instance_times,
            member_datasets: MemberDatasets::Named,
            reached: None,
        };
        service
            .query_states(&ContextTarget::Live, read, &PageWindow::offset(20, 0), CountPolicy::Omit)
            .await
            .expect("queried");
        pretty_assertions::assert_eq!(
            *store.instance_times.lock().expect("an unpoisoned record"),
            vec![instance_times, instance_times]
        );
    }
}
