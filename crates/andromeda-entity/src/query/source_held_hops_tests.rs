//! Clause 4.5.23.1: a hop of `q` reaches an entity a context source holds
//! through a Relationship annotated with an `objectType`, whether the store or
//! the memory decides the filter, and asks nothing where no hop or no source is
//! there to follow.

use crate::{
    error::EntityError,
    port::linked_target::LinkedTarget,
    query::{
        answer_list::AnswerList,
        hop_tenant_test_double::{Source, Sources, Store, Tenant, block_of_attributes, compiled, expanded, received, sensor, state},
        local_read::{LocalRead, MemberDatasets},
        pending_step::chains_of,
        service_test_double::admitted_query,
        source_held_hops::SourceHeldHops,
    },
};
use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
use andromeda_federation::split_entities::SplitEntities;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::{admission::LinkedOperation, filter_hops::FilterHops};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_query::{
    candidate_filters::CandidateFilters,
    entity::compiled::CompiledEntityQuery,
    filter::{
        Filter,
        compilation::admit_q_filter,
        language_targeting::LanguageTargeting,
        reading::{source_held_targets::TargetHolders, term_reading::Test},
    },
    name_stage::Written,
    projection::instance_system_times::InstanceSystemTimes,
};
use andromeda_ngsi_ld_query_evaluation::queried_entity::linked_entities::TargetDeclaration;
use andromeda_ngsi_ld_representation::join_mode::JoinMode;
use andromeda_ngsi_ld_request::{deferred_split_filters::DeferredSplitFilters, error::ParameterError};
use chrono::Utc;
use sonic_rs::json;
use std::sync::Arc;

/// What the hops of `q`, over whole Entities, reach at the sources of `tenant`
/// in the live branch.
async fn followed(tenant: &Tenant, q: &str) -> Result<SourceHeldHops, EntityError> {
    tenant
        .service
        .source_held_hops(&ContextTarget::Live, &compiled(q), SplitEntities::Complete)
        .await
}

/// The entities the filter of `compiled` names beside its hops, by the
/// Relationship naming them.
fn named(compiled: &CompiledEntityQuery) -> Vec<(String, Vec<String>)> {
    let q = compiled.selection.q.as_ref().expect("the query keeps its filter");
    q.reading()
        .terms()
        .into_iter()
        .filter_map(|term| match term.test() {
            Test::Names(named) => Some((term.attribute().to_string(), named.targets().ids().iter().map(ToString::to_string).collect())),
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

fn target(id: &str) -> LinkedTarget {
    declared(id, "Room")
}

/// The target `id` the store does not hold, declared of the type `object_type`.
fn declared(id: &str, object_type: &str) -> LinkedTarget {
    LinkedTarget {
        id: id.parse().expect("an identifier"),
        types: vec![format!("https://example.com/{object_type}").parse().expect("a type")],
        holders: TargetHolders::Sources,
    }
}

const WARM: &str = "\"https://example.com/room\"{\"https://example.com/temperature\"}>30";
const IN_NORTH: &str = "\"https://example.com/room\"{\"https://example.com/building\"{\"https://example.com/name\"}}==\"north\"";

/// The tenant of `store` whose one source, registered for Rooms, holds
/// `entities`.
fn tenant(store: Store, entities: Vec<EntityState>) -> Tenant {
    Tenant::of(store, Sources::from(vec![Source::of_rooms(entities)]))
}

/// A store naming two Rooms it does not hold, in the Building it holds.
fn two_rooms_elsewhere() -> Store {
    Store {
        entities: vec![building("urn:b:1", "north")],
        unheld: vec![target("urn:r:1"), target("urn:r:2")],
        ..Store::default()
    }
}

/// A store naming two Rooms only a source holds, one warm and one cold.
fn two_rooms_at_a_source() -> Tenant {
    tenant(two_rooms_elsewhere(), vec![room("urn:r:1", 35, "urn:b:1"), room("urn:r:2", 20, "urn:b:2")])
}

/// The same store without a registration.
fn two_rooms_at_no_source() -> Tenant {
    Tenant::of(two_rooms_elsewhere(), Sources::from(Vec::new()))
}

/// The store is told of the entities the rest of the term holds for, and of no
/// other, and lists and fetches the targets once.
#[tokio::test]
async fn a_stored_query_names_the_source_held_entities_its_hop_holds_for() {
    let tenant = two_rooms_at_a_source();
    let followed = followed(&tenant, WARM).await.expect("the hop is followed");
    let query = followed.applied_to(Arc::new(compiled(WARM)));
    pretty_assertions::assert_eq!(named(&query), vec![("https://example.com/room".to_owned(), vec!["urn:r:1".to_owned()])]);
    pretty_assertions::assert_eq!(tenant.listed(), vec![vec!["https://example.com/room".to_owned()]]);
    pretty_assertions::assert_eq!(tenant.asked(), vec![vec!["urn:r:1".to_owned(), "urn:r:2".to_owned()]]);
}

/// Table 4.20-1: a source that offers the retrieval of an entity and no query is asked for
/// each Room on its own, as the join of the same answer asks it. An auxiliary one never
/// supplies a missing Room (clause 4.3.6.2), so it is asked for none.
#[tokio::test]
async fn a_hop_lands_on_the_entities_of_a_source_that_offers_no_query() {
    let rooms = || vec![room("urn:r:1", 35, "urn:b:1"), room("urn:r:2", 20, "urn:b:2")];
    let sources = |retrieving: Source| Sources::from(vec![retrieving.retrieved(), Source::of_rooms(rooms()).retrieved().auxiliary()]);
    let tenant = Tenant::of(two_rooms_elsewhere(), sources(Source::of_rooms(rooms())));
    let followed = followed(&tenant, WARM).await.expect("the hop is followed");
    let query = followed.applied_to(Arc::new(compiled(WARM)));
    pretty_assertions::assert_eq!(named(&query), vec![("https://example.com/room".to_owned(), vec!["urn:r:1".to_owned()])]);
    let asked: Vec<(usize, Vec<String>)> = tenant.sent().into_iter().map(|request| (request.source, request.ids)).collect();
    pretty_assertions::assert_eq!(asked, [(0, vec!["urn:r:1".to_owned()]), (0, vec!["urn:r:2".to_owned()])]);
}

/// Clause 4.3.6.7: the entities naming a Room its source did not answer were not
/// checked, so an Entity Map created then lists the candidates. Once the source
/// answers it lists the matches, and so it does over an answer reused from a
/// cache, whose warning (clause 6.3.17) is kept.
#[tokio::test]
async fn a_map_created_while_a_source_leaves_a_hop_unanswered_lists_the_candidates() {
    let source = Source {
        silent: vec![1],
        cached: vec![3],
        ..Source::of_rooms(vec![room("urn:r:1", 35, "urn:b:1")])
    };
    let tenant = Tenant::of(two_rooms_elsewhere(), Sources::from(vec![source]));
    let (query, context) = (admitted_query("type=Sensor"), ContextSpec::core_only());
    for (warned, filters) in [
        (true, CandidateFilters::Deferred),
        (false, CandidateFilters::Applied),
        (true, CandidateFilters::Applied),
    ] {
        let hops = followed(&tenant, WARM).await.expect("the hop is followed");
        let read = LocalRead {
            query: &query,
            context: &context,
            language_targeting: LanguageTargeting::Specification,
            filters: CandidateFilters::Applied,
            instance_times: InstanceSystemTimes::Unneeded,
            member_datasets: MemberDatasets::Named,
            reached: Some(&hops),
        };
        pretty_assertions::assert_eq!(read.creating_a_map().filters, filters, "{:?}", hops.failures());
        pretty_assertions::assert_eq!(hops.failures().is_empty(), !warned, "{:?}", hops.failures());
    }
}

/// Two terms crossing one Relationship read its targets once.
#[tokio::test]
async fn two_terms_across_one_relationship_list_and_fetch_its_targets_once() {
    let tenant = two_rooms_at_a_source();
    let q = format!("{WARM};\"https://example.com/room\"{{\"https://example.com/temperature\"}}<40");
    let followed = followed(&tenant, &q).await.expect("the hop is followed");
    pretty_assertions::assert_eq!(named(&followed.applied_to(Arc::new(compiled(&q)))).len(), 2);
    pretty_assertions::assert_eq!((tenant.listed().len(), tenant.asked().len()), (1, 1));
}

/// A term past a second hop is judged with the entity that hop reaches in the
/// store.
#[tokio::test]
async fn a_source_held_entity_is_judged_through_the_entities_the_store_holds() {
    let tenant = two_rooms_at_a_source();
    let followed = followed(&tenant, IN_NORTH).await.expect("the hops are followed");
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
    for (tenant, q, target) in [
        (two_rooms_at_a_source(), local, &ContextTarget::Live),
        (two_rooms_at_no_source(), WARM, &ContextTarget::Live),
        (two_rooms_at_no_source(), IN_NORTH, &ContextTarget::Live),
        (two_rooms_at_a_source(), WARM, &snapshot),
    ] {
        let query = Arc::new(compiled(q));
        let followed = tenant
            .service
            .source_held_hops(target, &query, SplitEntities::Complete)
            .await
            .expect("nothing is read");
        assert!(Arc::ptr_eq(&followed.applied_to(Arc::clone(&query)), &query), "{target:?} {q}");
        pretty_assertions::assert_eq!(
            (tenant.listed().len(), tenant.batches().len(), tenant.asked().len()),
            (0, 0, 0),
            "{target:?} {q}"
        );
    }
}

/// Clause 4.12: a hop reaching more entities than one request gathers refuses
/// the query before a source is asked, naming the setting.
#[tokio::test]
async fn more_targets_than_one_request_gathers_refuse_the_query() {
    let tenant = tenant(
        Store {
            unheld: ["urn:r:1", "urn:r:2", "urn:r:3", "urn:r:4", "urn:r:5"].map(target).into(),
            ..Store::default()
        },
        Vec::new(),
    );
    let refused = followed(&tenant, WARM).await.expect_err("four targets pass a limit of three");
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
    let tenant = tenant(
        Store {
            unheld: nowhere.chain(elsewhere).chain([target("urn:r:1"), target("urn:r:2")]).collect(),
            ..Store::default()
        },
        vec![room("urn:r:1", 35, "urn:b:1"), room("urn:r:2", 20, "urn:b:2")],
    );
    let followed = followed(&tenant, WARM).await.expect("two targets are within the limit of three");
    let query = followed.applied_to(Arc::new(compiled(WARM)));
    pretty_assertions::assert_eq!(named(&query), vec![("https://example.com/room".to_owned(), vec!["urn:r:1".to_owned()])]);
    pretty_assertions::assert_eq!(tenant.asked(), vec![vec!["urn:r:1".to_owned(), "urn:r:2".to_owned()]]);
    pretty_assertions::assert_eq!(tenant.listed().len(), 4, "one page of Nowhere, two of other Rooms and the last");
}

/// A target no source is registered for is asked of none by a filter matched in
/// memory either.
#[tokio::test]
async fn an_in_memory_filter_asks_only_for_what_a_source_is_registered_for() {
    let tenant = two_rooms_at_a_source();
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
    let tenant = two_rooms_at_a_source();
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
                .map(|(id, room)| received(sensor(id, room, Some("https://example.com/Room"))))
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
    let tenant = two_rooms_at_a_source();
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
    let tenant = two_rooms_at_no_source();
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
    let tenant = two_rooms_at_a_source();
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

/// A `room` or `floor` Relationship of the Sensor `id` to Room 1, declared of
/// `object_type`.
fn sensing(id: &str, relationship: &str, object_type: &str) -> EntityState {
    let full = |name: &str| format!("https://example.com/{name}");
    let mut document = json!({"@id": id, "@type": [full("Sensor")]});
    document[full(relationship).as_str()] = json!([{
        "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
        "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "urn:r:1"}],
        "https://uri.etsi.org/ngsi-ld/hasObjectType": [{"@id": full(object_type)}]
    }]);
    state(&json!([document]))
}

/// Room 1 of `types`, its `temperature` and `humidity` those given.
fn climate(types: &[&str], temperature: Option<i64>, humidity: Option<i64>) -> EntityState {
    let full = |name: &str| format!("https://example.com/{name}");
    let mut document = json!({"@id": "urn:r:1", "@type": types.iter().map(|name| full(name)).collect::<Vec<_>>()});
    for (name, value) in [("temperature", temperature), ("humidity", humidity)] {
        if let Some(value) = value {
            document[full(name).as_str()] =
                json!([{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": value}]}]);
        }
    }
    state(&json!([document]))
}

/// A whole Entity is held where it is, and a hop lands on what the sources answered
/// when it was followed: Sensor 1 names Room 1 as a Room and Sensor 2 as a Hall, and
/// each hop is judged by the version its own type led to, whether one source has
/// both under a block for each type or two sources have one each. The Room is asked
/// for once under each type, and by that type alone.
#[tokio::test]
async fn each_hop_over_whole_entities_keeps_the_version_it_landed_on() {
    let one_source = || {
        vec![Source {
            blocks: vec![block_of_attributes("Room", &["temperature"]), block_of_attributes("Hall", &["humidity"])],
            ..Source::of_rooms(vec![climate(&["Room", "Hall"], Some(35), Some(60))])
        }]
    };
    let two_sources = || {
        vec![
            Source::of_rooms(vec![climate(&["Room"], Some(35), None)]),
            Source::of("Hall", vec![climate(&["Hall"], None, Some(60))]),
        ]
    };
    let warm_or_humid =
        "\"https://example.com/room\"{\"https://example.com/temperature\"}>30|\"https://example.com/floor\"{\"https://example.com/humidity\"}>50";
    for sources in [one_source(), two_sources()] {
        let store = Store {
            entities: vec![sensing("urn:s:1", "room", "Room"), sensing("urn:s:2", "floor", "Hall")],
            ..Store::default()
        };
        let tenant = Tenant::of(store, Sources::from(sources));
        let followed = followed(&tenant, warm_or_humid).await.expect("the hops are followed");
        let query = followed.applied_to(Arc::new(compiled(warm_or_humid)));
        let room = || vec!["urn:r:1".to_owned()];
        let mut told = named(&query);
        told.sort_unstable();
        pretty_assertions::assert_eq!(
            told,
            [
                ("https://example.com/floor".to_owned(), room()),
                ("https://example.com/room".to_owned(), room())
            ]
        );
        pretty_assertions::assert_eq!(tenant.asked(), [room(), room()]);
        pretty_assertions::assert_eq!(tenant.asked_as(), [["https://example.com/Hall"], ["https://example.com/Room"]]);
    }
}
