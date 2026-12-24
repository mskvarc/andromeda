//! Clause 4.5.23.1: a hop of `q` reaches an entity a context source holds
//! through a Relationship annotated with an `objectType`, whether the store or
//! the memory decides the filter, and asks nothing where no hop or no source is
//! there to follow.

use crate::{
    configured_policy::{filter_complexity_limits, geometry_census_limits},
    error::EntityError,
    port::{
        linked_target::{LinkedTarget, ListedTargets, TargetListing},
        page_heads::{EntryStream, PageHead, PageHeads},
        query::{EntityQueryStore, PageRead},
        retrieved_entity::RetrievedEntity,
        retrieved_entity_reader::RetrievedEntityReader,
        target_coverage::TargetCoverage,
    },
    query::{
        EntityQueryService,
        answer_list::AnswerList,
        linked_filter_states::chains_of,
        remote_linked::RemoteLinkedEntitySource,
        source_held_hops::SourceHeldHops,
    },
    spatial_acceleration::SpatialAcceleration,
};
use andromeda_configuration::schema::request_limits::RequestLimitsConfig;
use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_linked_retrieval::{admission::LinkedOperation, filter_hops::FilterHops, held::HeldIdentifiers, source::RemoteResolution};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{entity_system_times::EntitySystemTimes, notification::SysAttrsSnapshot};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    entity_selection::EntitySelection,
    filter::{
        Filter,
        compilation::admit_q_filter,
        compiled_filter::CompiledFilter,
        language_matching::LanguageMatching,
        language_targeting::LanguageTargeting,
        reading::term_reading::Test,
    },
    geo::{admission::GeoQueryAdmission, near_distance_band::NearDistanceBand},
    name_stage::{Expanded, Written},
    page_window::PageWindow,
    projection::{instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes},
};
use andromeda_ngsi_ld_query_evaluation::queried_entity::linked_entities::TargetDeclaration;
use andromeda_ngsi_ld_representation::join_mode::JoinMode;
use andromeda_ngsi_ld_request::{deferred_split_filters::DeferredSplitFilters, error::ParameterError};
use andromeda_tenancy::tenant_ref::TenantRef;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sonic_rs::json;
use std::{
    collections::HashMap,
    num::{NonZeroU32, NonZeroUsize},
    sync::{Arc, Mutex},
};

/// A store holding a few entities, whose Relationships name the `unheld`
/// targets, noting each chain it lists them along and each batch it reads.
#[derive(Default)]
struct Store {
    entities: Vec<EntityState>,
    unheld: Vec<LinkedTarget>,
    listed: Mutex<Vec<Vec<String>>>,
    batches: Mutex<Vec<Vec<String>>>,
}

fn unread(method: &str) -> EntityError {
    panic!("following a hop never calls {method}")
}

#[async_trait]
impl RetrievedEntityReader for Store {
    async fn get_batch(&self, _target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, RetrievedEntity>, EntityError> {
        self.batches
            .lock()
            .expect("the log is not poisoned")
            .push(ids.iter().map(ToString::to_string).collect());
        let epoch = DateTime::<Utc>::UNIX_EPOCH;
        Ok(self
            .entities
            .iter()
            .filter(|state| ids.contains(state.id()))
            .map(|state| {
                (
                    state.id().clone(),
                    RetrievedEntity {
                        state: Arc::new(state.clone()),
                        sys_attrs: SysAttrsSnapshot {
                            created_at: epoch,
                            modified_at: epoch,
                            expires_at: None,
                        },
                    },
                )
            })
            .collect())
    }

    async fn get_with_sys_attrs(
        &self,
        _target: &ContextTarget,
        _id: &Identifier,
        _returned: &ReturnedAttributes<'_>,
        _instance_times: InstanceSystemTimes,
    ) -> Result<Option<RetrievedEntity>, EntityError> {
        Err(unread("get_with_sys_attrs"))
    }
}

#[async_trait]
impl EntityQueryStore for Store {
    async fn query_heads(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _window: &PageWindow,
        _count: CountPolicy,
    ) -> Result<PageHeads, EntityError> {
        Err(unread("query_heads"))
    }

    async fn entities_of_heads(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _heads: &[PageHead],
        _instance_times: InstanceSystemTimes,
    ) -> Result<EntryStream, EntityError> {
        Err(unread("entities_of_heads"))
    }

    async fn query_page(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _window: &PageWindow,
        _count: CountPolicy,
        _instance_times: InstanceSystemTimes,
    ) -> Result<PageRead, EntityError> {
        Err(unread("query_page"))
    }

    async fn query_ids(&self, _target: &ContextTarget, _compiled: &CompiledEntityQuery, _window: &PageWindow) -> Result<Vec<Identifier>, EntityError> {
        Err(unread("query_ids"))
    }

    async fn unheld_targets(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        listing: &TargetListing<'_>,
    ) -> Result<ListedTargets, EntityError> {
        self.listed
            .lock()
            .expect("the log is not poisoned")
            .push(listing.chain.iter().map(ToString::to_string).collect());
        let mut left: Vec<LinkedTarget> = self
            .unheld
            .iter()
            .filter(|target| target.object_types.iter().any(|object_type| !listing.uncovered.contains(object_type)))
            .filter(|target| listing.from.is_none_or(|from| target.id.as_str() >= from.as_str()))
            .cloned()
            .collect();
        let continues_from = left.get(PAGE).map(|next| next.id.as_uri().clone());
        left.truncate(PAGE);
        Ok(ListedTargets { targets: left, continues_from })
    }
}

/// How many targets the store lists at once, in the order of their identifiers.
const PAGE: usize = 2;

/// Whether the tenant holds a registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Registered {
    Some,
    None,
}

/// The context sources of the tenant, holding `entities`, noting the targets
/// each call asks them for.
#[derive(Debug)]
struct Sources {
    registered: Registered,
    entities: Vec<EntityState>,
    asked: Mutex<Vec<Vec<String>>>,
}

/// The most targets the sources of the tests are asked for.
const LIMIT: NonZeroU32 = NonZeroU32::MIN.saturating_add(2);

#[async_trait]
impl RemoteLinkedEntitySource for Sources {
    async fn fetch_linked(
        &self,
        _id: &Identifier,
        _remaining_depth: NonZeroU32,
        _held: HeldIdentifiers<'_>,
        _context: &ContextSpec,
    ) -> Result<RemoteResolution<ReceivedState>, EntityError> {
        Err(unread("fetch_linked"))
    }

    fn concurrency(&self) -> NonZeroUsize {
        NonZeroUsize::MIN
    }

    fn reaches_sources(&self) -> bool {
        self.registered == Registered::Some
    }

    fn target_limit(&self) -> NonZeroU32 {
        LIMIT
    }

    /// The sources are registered for the Rooms named `urn:r:…`.
    async fn coverage(&self, types: &[EntityTypeName]) -> Result<TargetCoverage, EntityError> {
        let rooms = json!({"entities": [{"type": "https://example.com/Room", "idPattern": "^urn:r:"}]});
        let registered = types.iter().any(|name| name.as_str() == "https://example.com/Room");
        Ok(TargetCoverage::new(
            registered
                .then(|| sonic_rs::from_value(&rooms).expect("a registration block"))
                .into_iter()
                .collect(),
        ))
    }

    async fn fetch_targets(&self, targets: &[LinkedTarget]) -> Result<RemoteResolution<ReceivedState>, EntityError> {
        self.asked
            .lock()
            .expect("the log is not poisoned")
            .push(targets.iter().map(|target| target.id.to_string()).collect());
        Ok(RemoteResolution {
            entities: self
                .entities
                .iter()
                .filter(|held| targets.iter().any(|target| target.id == *held.id()))
                .map(|held| ReceivedState {
                    state: held.clone(),
                    system_times: EntitySystemTimes::default(),
                    linked: Vec::new(),
                })
                .collect(),
            failures: Vec::new(),
        })
    }
}

/// A tenant's store and context sources, and the service over both.
struct Tenant {
    store: Arc<Store>,
    sources: Arc<Sources>,
    service: EntityQueryService,
}

impl Tenant {
    fn new(store: Store, registered: Registered, at_sources: Vec<EntityState>) -> Tenant {
        let store = Arc::new(store);
        let sources = Arc::new(Sources {
            registered,
            entities: at_sources,
            asked: Mutex::new(Vec::new()),
        });
        let service = EntityQueryService::builder()
            .retrieved_entities(Arc::clone(&store) as Arc<dyn RetrievedEntityReader>)
            .query_store(Arc::clone(&store) as Arc<dyn EntityQueryStore>)
            .engine(JsonLdEngine::builder().allow_remote(false).build().expect("build engine"))
            .spatial(SpatialAcceleration::StoreVerified)
            .tenant(TenantRef::UnnamedDefault)
            .remote_linked(Some(Arc::clone(&sources) as Arc<dyn RemoteLinkedEntitySource>))
            .geo_admission(GeoQueryAdmission::new(
                geometry_census_limits(&RequestLimitsConfig::default()),
                NearDistanceBand::Refused,
            ))
            .language_targeting(LanguageTargeting::Specification)
            .filter_complexity(filter_complexity_limits(&RequestLimitsConfig::default()))
            .build();
        Tenant { store, sources, service }
    }

    /// The chains the store listed the unheld targets of.
    fn listed(&self) -> Vec<Vec<String>> {
        self.store.listed.lock().expect("the log is not poisoned").clone()
    }

    /// The batches the store read.
    fn batches(&self) -> Vec<Vec<String>> {
        self.store.batches.lock().expect("the log is not poisoned").clone()
    }

    /// The targets each call asked the sources for.
    fn asked(&self) -> Vec<Vec<String>> {
        self.sources.asked.lock().expect("the log is not poisoned").clone()
    }

    /// What the hops of `q` reach at the sources in the live branch.
    async fn followed(&self, q: &str) -> Result<SourceHeldHops, EntityError> {
        self.service.source_held_hops(&ContextTarget::Live, &compiled(q)).await
    }
}

fn expanded(q: &str) -> Filter<Expanded> {
    q.parse::<Filter<Written>>()
        .expect("the filter parses")
        .into_expanded()
        .expect("absolute names")
}

fn compiled(q: &str) -> CompiledEntityQuery {
    let q = CompiledFilter::new(expanded(q), LanguageMatching::TagEquality);
    CompiledEntityQuery::builder().selection(EntitySelection::builder().q(Some(q)).build()).build()
}

/// The entities the filter of `compiled` names beside its hops, by the
/// Relationship naming them.
fn named(compiled: &CompiledEntityQuery) -> Vec<(String, Vec<String>)> {
    let q = compiled.selection.q.as_ref().expect("the query keeps its filter");
    q.reading()
        .terms()
        .into_iter()
        .filter_map(|term| match term.test() {
            Test::Names(targets) => Some((term.attribute().to_string(), targets.ids().iter().map(ToString::to_string).collect())),
            Test::Exists | Test::Value(_) => None,
        })
        .collect()
}

/// A Room `id` of `temperature`, in the Building `building`.
fn room(id: &str, temperature: i64, building: &str) -> EntityState {
    state(&json!([{
        "@id": id,
        "@type": ["https://example.com/Room"],
        "https://example.com/temperature": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": temperature}]
        }],
        "https://example.com/building": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
            "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": building}]
        }]
    }]))
}

/// A Building `id` called `name`.
fn building(id: &str, name: &str) -> EntityState {
    state(&json!([{
        "@id": id,
        "@type": ["https://example.com/Building"],
        "https://example.com/name": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": name}]
        }]
    }]))
}

/// A Sensor `id` whose `room` names `room`, declared of `object_type` when one
/// is given.
fn sensor(id: &str, room: &str, object_type: Option<&str>) -> EntityState {
    let mut relationship = json!({
        "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
        "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": room}]
    });
    if let Some(object_type) = object_type {
        relationship["https://uri.etsi.org/ngsi-ld/hasObjectType"] = json!([{"@id": object_type}]);
    }
    state(&json!([{"@id": id, "@type": ["https://example.com/Sensor"], "https://example.com/room": [relationship]}]))
}

fn state(document: &sonic_rs::Value) -> EntityState {
    EntityState::from_slice(&sonic_rs::to_vec(document).expect("JSON")).expect("a stored state")
}

fn target(id: &str) -> LinkedTarget {
    declared(id, "Room")
}

/// The target `id`, declared of the type `object_type`.
fn declared(id: &str, object_type: &str) -> LinkedTarget {
    LinkedTarget {
        id: id.parse().expect("an identifier"),
        object_types: vec![format!("https://example.com/{object_type}").parse().expect("a type")],
    }
}

const WARM: &str = "\"https://example.com/room\"{\"https://example.com/temperature\"}>30";
const IN_NORTH: &str = "\"https://example.com/room\"{\"https://example.com/building\"{\"https://example.com/name\"}}==\"north\"";

/// A store naming two Rooms only a source holds, one warm and one cold.
fn two_rooms_at_a_source(registered: Registered) -> Tenant {
    Tenant::new(
        Store {
            entities: vec![building("urn:b:1", "north")],
            unheld: vec![target("urn:r:1"), target("urn:r:2")],
            ..Store::default()
        },
        registered,
        vec![room("urn:r:1", 35, "urn:b:1"), room("urn:r:2", 20, "urn:b:2")],
    )
}

/// The store is told of the entities the rest of the term holds for, and of no
/// other, and lists and fetches the targets once.
#[tokio::test]
async fn a_stored_query_names_the_source_held_entities_its_hop_holds_for() {
    let tenant = two_rooms_at_a_source(Registered::Some);
    let followed = tenant.followed(WARM).await.expect("the hop is followed");
    let query = followed.applied_to(Arc::new(compiled(WARM)));
    pretty_assertions::assert_eq!(named(&query), vec![("https://example.com/room".to_owned(), vec!["urn:r:1".to_owned()])]);
    pretty_assertions::assert_eq!(tenant.listed(), vec![vec!["https://example.com/room".to_owned()]]);
    pretty_assertions::assert_eq!(tenant.asked(), vec![vec!["urn:r:1".to_owned(), "urn:r:2".to_owned()]]);
}

/// Two terms crossing one Relationship read its targets once.
#[tokio::test]
async fn two_terms_across_one_relationship_list_and_fetch_its_targets_once() {
    let tenant = two_rooms_at_a_source(Registered::Some);
    let q = format!("{WARM};\"https://example.com/room\"{{\"https://example.com/temperature\"}}<40");
    let followed = tenant.followed(&q).await.expect("the hop is followed");
    pretty_assertions::assert_eq!(named(&followed.applied_to(Arc::new(compiled(&q)))).len(), 2);
    pretty_assertions::assert_eq!((tenant.listed().len(), tenant.asked().len()), (1, 1));
}

/// A term past a second hop is judged with the entity that hop reaches in the
/// store.
#[tokio::test]
async fn a_source_held_entity_is_judged_through_the_entities_the_store_holds() {
    let tenant = two_rooms_at_a_source(Registered::Some);
    let followed = tenant.followed(IN_NORTH).await.expect("the hops are followed");
    let query = followed.applied_to(Arc::new(compiled(IN_NORTH)));
    assert!(
        named(&query).contains(&("https://example.com/room".to_owned(), vec!["urn:r:1".to_owned()])),
        "{:?}",
        named(&query)
    );
}

/// A filter that follows no Relationship, a tenant without a registration and a
/// Snapshot, which holds what it captured, cost no statement and no request:
/// the query runs as it was compiled.
#[tokio::test]
async fn nothing_is_read_or_asked_without_a_hop_or_without_a_source() {
    let local = "\"https://example.com/height\"==1;\"https://example.com/room\"==\"urn:r:1\"";
    let snapshot = ContextTarget::Snapshot(SnapshotTarget::published(
        SnapshotKey::try_from(1).expect("a positive key"),
        "urn:ngsi-ld:Snapshot:1".parse().expect("a Snapshot id"),
    ));
    for (registered, q, target) in [
        (Registered::Some, local, &ContextTarget::Live),
        (Registered::None, WARM, &ContextTarget::Live),
        (Registered::None, IN_NORTH, &ContextTarget::Live),
        (Registered::Some, WARM, &snapshot),
    ] {
        let tenant = two_rooms_at_a_source(registered);
        let query = Arc::new(compiled(q));
        let followed = tenant.service.source_held_hops(target, &query).await.expect("nothing is read");
        assert!(Arc::ptr_eq(&followed.applied_to(Arc::clone(&query)), &query), "{registered:?} {q}");
        pretty_assertions::assert_eq!(
            (tenant.listed().len(), tenant.batches().len(), tenant.asked().len()),
            (0, 0, 0),
            "{registered:?} {q}"
        );
    }
}

/// Clause 4.12: a hop reaching more entities than one request gathers refuses
/// the query before a source is asked, naming the setting.
#[tokio::test]
async fn more_targets_than_one_request_gathers_refuse_the_query() {
    let tenant = Tenant::new(
        Store {
            unheld: ["urn:r:1", "urn:r:2", "urn:r:3", "urn:r:4", "urn:r:5"].map(target).into(),
            ..Store::default()
        },
        Registered::Some,
        Vec::new(),
    );
    let refused = tenant.followed(WARM).await.expect_err("four targets pass a limit of three");
    assert!(matches!(refused, EntityError::LinkedTargets(_)), "{refused:?}");
    assert!(refused.to_string().contains("federation.query.max_entities"), "{refused}");
    pretty_assertions::assert_eq!(tenant.asked().len(), 0);
}

/// Clause 5.12: only a target a registration matches can be asked for, by its
/// type and its identifier, so the others count towards no limit. Those of a
/// type no source is registered for are not listed again after the page that
/// shows it.
#[tokio::test]
async fn targets_no_source_is_registered_for_refuse_no_query() {
    let nowhere = (1..=9).map(|n| declared(&format!("urn:a:{n}"), "Nowhere"));
    let elsewhere = (1..=4).map(|n| target(&format!("urn:other:{n}")));
    let tenant = Tenant::new(
        Store {
            unheld: nowhere.chain(elsewhere).chain([target("urn:r:1"), target("urn:r:2")]).collect(),
            ..Store::default()
        },
        Registered::Some,
        vec![room("urn:r:1", 35, "urn:b:1"), room("urn:r:2", 20, "urn:b:2")],
    );
    let followed = tenant.followed(WARM).await.expect("two targets are within the limit of three");
    let query = followed.applied_to(Arc::new(compiled(WARM)));
    pretty_assertions::assert_eq!(named(&query), vec![("https://example.com/room".to_owned(), vec!["urn:r:1".to_owned()])]);
    pretty_assertions::assert_eq!(tenant.asked(), vec![vec!["urn:r:1".to_owned(), "urn:r:2".to_owned()]]);
    pretty_assertions::assert_eq!(tenant.listed().len(), 4, "one page of Nowhere, two of other Rooms and the last");
}

/// A target no source is registered for is asked of none by a filter matched in
/// memory either.
#[tokio::test]
async fn an_in_memory_filter_asks_only_for_what_a_source_is_registered_for() {
    let tenant = two_rooms_at_a_source(Registered::Some);
    let roots: Vec<EntityState> = (1..=9)
        .map(|n| sensor(&format!("urn:s:{n}"), &format!("urn:a:{n}"), Some("https://example.com/Nowhere")))
        .chain([sensor("urn:s:10", "urn:r:1", Some("https://example.com/Room"))])
        .collect();
    let filter = expanded(WARM);
    tenant
        .service
        .distributed_linked_states(&ContextTarget::Live, &roots.iter().collect::<Vec<_>>(), chains_of(&filter), Utc::now())
        .await
        .expect("one target is within the limit of three");
    pretty_assertions::assert_eq!(tenant.asked(), vec![vec!["urn:r:1".to_owned()]]);
}

/// Clause 5.7.2.4: an entity merged from its parts that fails a conjunct
/// without a hop is in no answer, so what it links to is asked of nobody.
#[tokio::test]
async fn a_deferred_filter_asks_only_for_the_entities_its_other_conjuncts_leave() {
    let tenant = two_rooms_at_a_source(Registered::Some);
    let q = format!("\"https://example.com/room\"==\"urn:r:1\";{WARM}");
    let hops = FilterHops::new(LinkedOperation::QueryEntities, Some(JoinMode::Inline), None);
    let deferred = DeferredSplitFilters {
        q: Some(
            admit_q_filter::<ParameterError, _>(&q.parse::<Filter<Written>>().expect("q parses"), tenant.service.filter_admission(), &hops)
                .expect("the filter is admitted"),
        ),
        ..DeferredSplitFilters::default()
    };
    let compiled = compiled(WARM);
    let answered = tenant
        .service
        .answer_gathered(
            &ContextTarget::Live,
            [("urn:s:1", "urn:r:1"), ("urn:s:2", "urn:r:2")]
                .map(|(id, room)| ReceivedState {
                    state: sensor(id, room, Some("https://example.com/Room")),
                    system_times: EntitySystemTimes::default(),
                    linked: Vec::new(),
                })
                .into(),
            &deferred,
            AnswerList::of(&compiled),
            &ContextSpec::core_only(),
            LanguageTargeting::Specification,
        )
        .await
        .expect("the filters are decided");
    pretty_assertions::assert_eq!(
        answered.entities.iter().map(|entity| entity.state.id().to_string()).collect::<Vec<_>>(),
        ["urn:s:1"]
    );
    pretty_assertions::assert_eq!(tenant.asked(), vec![vec!["urn:r:1".to_owned()]]);
}

/// The hops of a filter matched in memory reach the same entities: those the
/// store holds, and through an annotated Relationship those a source holds,
/// all of a level asked for at once.
#[tokio::test]
async fn an_in_memory_filter_reaches_a_source_through_an_annotated_relationship() {
    let tenant = two_rooms_at_a_source(Registered::Some);
    let room_type = Some("https://example.com/Room");
    let roots = [
        sensor("urn:s:1", "urn:r:1", room_type),
        sensor("urn:s:2", "urn:r:2", room_type),
        sensor("urn:s:3", "urn:r:9", None),
    ];
    let filter = expanded(IN_NORTH);
    let gathered = tenant
        .service
        .distributed_linked_states(&ContextTarget::Live, &roots.iter().collect::<Vec<_>>(), chains_of(&filter), Utc::now())
        .await
        .expect("the hops are followed");
    let reached = |id: &str, declaration| gathered.linked.reached(&id.parse().expect("an identifier"), declaration).is_some();
    assert!(reached("urn:r:1", TargetDeclaration::Internal));
    assert!(!reached("urn:r:1", TargetDeclaration::Undeclared));
    assert!(reached("urn:b:1", TargetDeclaration::Undeclared));
    pretty_assertions::assert_eq!(tenant.asked(), vec![vec!["urn:r:1".to_owned(), "urn:r:2".to_owned()]]);
    pretty_assertions::assert_eq!(tenant.batches().len(), 2, "one read of the store for each level");
}

/// Without a registration the levels are read from the store alone.
#[tokio::test]
async fn an_in_memory_filter_asks_nothing_without_a_registration() {
    let tenant = two_rooms_at_a_source(Registered::None);
    let root = sensor("urn:s:1", "urn:r:1", Some("https://example.com/Room"));
    let filter = expanded(WARM);
    let gathered = tenant
        .service
        .distributed_linked_states(&ContextTarget::Live, &[&root], chains_of(&filter), Utc::now())
        .await
        .expect("the store answers");
    assert!(gathered.linked.is_empty());
    pretty_assertions::assert_eq!((tenant.batches().len(), tenant.asked().len()), (1, 0));
}

/// The hops of a Subscription end at the store: its evaluation never waits for a
/// source, whoever is registered.
#[tokio::test]
async fn the_hops_of_a_subscription_ask_no_source() {
    let tenant = two_rooms_at_a_source(Registered::Some);
    let room_type = Some("https://example.com/Room");
    let roots = [sensor("urn:s:1", "urn:r:1", room_type), sensor("urn:s:2", "urn:r:2", room_type)];
    let linked = tenant
        .service
        .linked_filter_states(&ContextTarget::Live, &roots.iter().collect::<Vec<_>>(), &[&expanded(IN_NORTH)], Utc::now())
        .await
        .expect("the store answers");
    assert!(linked.is_empty());
    pretty_assertions::assert_eq!((tenant.batches().len(), tenant.asked().len()), (1, 0));
}
