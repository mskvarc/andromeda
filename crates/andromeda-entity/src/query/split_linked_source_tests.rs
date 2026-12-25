//! Clauses 4.3.6.7 and 4.5.23: with split Entities a join shows a linked Entity from
//! the part stored here and those of every source registered for it, which is the
//! Entity a hop of the `q` of the same answer was decided on.

use crate::{
    error::EntityError,
    query::{
        answer_list::AnswerList,
        decided_filter_fixture::DecidedBy,
        entity_versions::VersionRead,
        expanded_fixture::{link, modified, named, part, property, two_that_change_types, undeclared, until},
        hop_tenant_test_double::{RegistrationReads, SentRequest, Source, Sources, Store, Tenant, block, compiled, received},
        linked_graph::LinkedReading,
        reached_entities::ReachedEntities,
    },
};
use andromeda_configuration::schema::federation::query::SplitEntitiesDefault;
use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
use andromeda_federation::split_entities::SplitEntities;
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::{
    admission::LinkedOperation,
    filter_hops::FilterHops,
    graph::{LinkedGraph, RootEdges},
    holding::{LinkedHolding, LinkedScope},
    join::TraversalBounds,
    typed::TypedEntities,
};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::system_instant::SystemInstant};
use andromeda_ngsi_ld_model::{entity::Entity, entity_system_times::EntitySystemTimes};
use andromeda_ngsi_ld_query::{
    filter::{Filter, compilation::admit_q_filter, language_targeting::LanguageTargeting},
    name_stage::Written,
};
use andromeda_ngsi_ld_representation::{join_mode::JoinMode, linked_resolution_failure::LinkedResolutionFailure, sys_attrs::SysAttrsInclusion};
use andromeda_ngsi_ld_request::{deferred_split_filters::DeferredSplitFilters, error::ParameterError};
use std::{collections::HashSet, num::NonZeroU32};

/// Which Entities a test joins from, and how.
struct Join<'j> {
    /// The holding of the Linked Entities.
    holding: LinkedHolding,
    /// How many levels are joined.
    level: u32,
    /// Whether system times are shown.
    sys_attrs: SysAttrsInclusion,
    /// What the holders of the roots nested.
    carried: &'j [ReceivedState],
    /// The context the answer is written in.
    context: ContextSpec,
    /// What the identifiers of the Sensors it is of start with.
    sensors: &'j str,
}

/// One level of split Entities, written with the names they are stored under.
const fn split<'j>() -> Join<'j> {
    Join {
        holding: LinkedHolding::Split,
        level: 1,
        sys_attrs: SysAttrsInclusion::Strip,
        carried: &[],
        context: ContextSpec::core_only(),
        sensors: "urn:s:",
    }
}

/// The Linked Entities `tenant` joins to its Sensors as `join` says, going on from
/// `reached`.
async fn joined(tenant: &Tenant, join: &Join<'_>, reached: Option<ReachedEntities>) -> LinkedGraph<Entity> {
    joined_in(&ContextTarget::Live, tenant, join, reached).await
}

/// As [`joined`], reading the branch `target`.
async fn joined_in(target: &ContextTarget, tenant: &Tenant, join: &Join<'_>, reached: Option<ReachedEntities>) -> LinkedGraph<Entity> {
    let sensors = tenant.store.entities.iter().filter(|entity| entity.id().as_str().starts_with(join.sensors));
    let sensors: Vec<ReceivedState> = sensors.cloned().map(received).collect();
    let written = VersionRead {
        id_override: None,
        sys_attrs: SysAttrsInclusion::Strip,
        dataset_ids: &[],
    };
    let roots = tenant
        .service
        .compact_versions(&sensors, &written, &join.context)
        .await
        .expect("the Sensors compact");
    let reading = LinkedReading {
        target,
        holding: join.holding,
        sys_attrs: join.sys_attrs,
        context: &join.context,
        carried: join.carried,
    };
    let bounds = TraversalBounds::of(NonZeroU32::new(join.level), None);
    tenant
        .service
        .linked_graph(RootEdges::of::<TypedEntities>(&roots), &bounds, reading, reached)
        .await
        .expect("the store reads")
}

/// The Entities `graph` holds, each by its identifier with the names of its
/// Attributes.
fn shown(graph: &LinkedGraph<Entity>) -> Vec<(String, Vec<String>)> {
    let names = |entity: &Entity| {
        let names = entity.attribute_member_names();
        let mut names: Vec<String> = names.map(|name| name.trim_start_matches("https://example.com/").to_owned()).collect();
        names.sort_unstable();
        names
    };
    let mut shown: Vec<(String, Vec<String>)> = graph.nodes.iter().map(|(id, entity)| (id.to_string(), names(entity))).collect();
    shown.sort_unstable();
    shown
}

fn entity(id: &str, names: &[&str]) -> (String, Vec<String>) {
    (id.to_owned(), names.iter().map(|name| (*name).to_owned()).collect())
}

/// The value the Attribute `name` of the Entity `id` in `graph` is written with.
fn value(graph: &LinkedGraph<Entity>, id: &str, name: &str) -> i64 {
    let document = sonic_rs::to_string(&graph.nodes[&id.parse::<Identifier>().expect("an identifier")]).expect("the Entity writes");
    let document: sonic_rs::Value = sonic_rs::from_str(&document).expect("JSON");
    sonic_rs::from_value(&document[format!("https://example.com/{name}").as_str()]["value"]).expect("a number")
}

/// A tenant storing `stored` beside Sensor 1, whose `room` names Room 1 with its type.
fn beside_sensor_1(stored: Vec<EntityState>, sources: Vec<Source>) -> Tenant {
    let mut entities = vec![part("urn:s:1", "Sensor", &[("room", link("urn:r:1", "Room"))])];
    entities.extend(stored);
    Tenant::of(Store { entities, ..Store::default() }, Sources::from(sources))
}

fn sent(source: usize, ids: &[&str], kind: &str) -> SentRequest {
    SentRequest {
        source,
        ids: ids.iter().map(ToString::to_string).collect(),
        types: vec![format!("https://example.com/{kind}")],
    }
}

/// The split Entities the store was told of for the hops of `q`.
async fn followed_by_the_store(tenant: &Tenant, q: &str) -> (Option<ReachedEntities>, Vec<LinkedResolutionFailure>) {
    let query = compiled(&named(q));
    let hops = tenant.service.source_held_hops(&ContextTarget::Live, &query, SplitEntities::Split).await;
    let mut hops = hops.expect("the hops are followed");
    (hops.take_reached(), hops.failures().to_vec())
}

/// The split Entities `q` was decided on over the merged Sensors.
async fn followed_in_memory(tenant: &Tenant, q: &str) -> (Option<ReachedEntities>, Vec<LinkedResolutionFailure>) {
    let hops = FilterHops::new(LinkedOperation::QueryEntities, Some(JoinMode::Inline), NonZeroU32::new(4));
    let q = named(q).parse::<Filter<Written>>().expect("q parses");
    let deferred = DeferredSplitFilters {
        q: Some(admit_q_filter::<ParameterError, _>(&q, tenant.service.filter_admission(), &hops).expect("the filter is admitted")),
        ..DeferredSplitFilters::default()
    };
    let sensors = tenant.store.entities.iter().filter(|entity| entity.id().as_str().starts_with("urn:s:"));
    let context = ContextSpec::core_only();
    let answered = tenant.service.answer_gathered(
        &ContextTarget::Live,
        sensors.cloned().map(received).collect(),
        &deferred,
        AnswerList::UNRESTRICTED,
        &context,
        LanguageTargeting::Specification,
    );
    let mut reached = answered.await.expect("the filter is decided").reached;
    let failures = reached.as_mut().map_or_default(ReachedEntities::take_failures);
    (reached, failures)
}

/// Room 1 has a part here and one at a source, Room 2 is at the source alone and Room 3
/// here alone. A Relationship without an `objectType` reaches what is stored here, and
/// then the whole of it (clause 4.5.23.1).
#[tokio::test]
async fn a_linked_entity_is_joined_in_all_its_parts() {
    let tenant = Tenant::of(
        Store {
            entities: vec![
                part("urn:r:1", "Room", &[("temperature", property(20))]),
                part("urn:r:3", "Room", &[("temperature", property(20))]),
                part("urn:s:1", "Sensor", &[("room", undeclared("urn:r:1")), ("bare", undeclared("urn:r:4"))]),
                part("urn:s:2", "Sensor", &[("room", link("urn:r:2", "Room"))]),
                part("urn:s:3", "Sensor", &[("room", link("urn:r:3", "Room"))]),
            ],
            ..Store::default()
        },
        Sources::from(vec![Source::of_rooms(
            [1, 2, 4].map(|n| part(&format!("urn:r:{n}"), "Room", &[("humidity", property(60))])).to_vec(),
        )]),
    );
    let graph = joined(&tenant, &split(), None).await;
    pretty_assertions::assert_eq!(
        shown(&graph),
        [
            entity("urn:r:1", &["humidity", "temperature"]),
            entity("urn:r:2", &["humidity"]),
            entity("urn:r:3", &["temperature"]),
        ]
    );
    pretty_assertions::assert_eq!(tenant.sent(), [sent(0, &["urn:r:1", "urn:r:2", "urn:r:3"], "Room")]);
}

/// Clause 4.5.23.1: a Relationship without an `objectType` leads to no Room a source alone
/// holds, also where the filter reached the Room through that of a Sensor left out of the
/// answer.
#[tokio::test]
async fn a_relationship_without_an_object_type_leads_to_no_entity_a_source_alone_holds() {
    let tenant = Tenant::of(
        Store {
            entities: vec![
                part("urn:s:1", "Sensor", &[("room", link("urn:r:1", "Room"))]),
                part("urn:s:2", "Sensor", &[("room", undeclared("urn:r:1"))]),
            ],
            ..Store::default()
        },
        Sources::from(vec![Source::of_rooms(vec![part("urn:r:1", "Room", &[("humidity", property(60))])])]),
    );
    let (reached, _) = followed_by_the_store(&tenant, "room{humidity}>50").await;
    let of_the_second = Join { sensors: "urn:s:2", ..split() };
    let graph = joined(&tenant, &of_the_second, reached).await;
    pretty_assertions::assert_eq!(shown(&graph), []);
}

/// Floor 1 declares Room 1, which names it, a Hall. The Room gains the part of the Halls,
/// and nothing else is read again: neither the store nor the registrations for the Floor,
/// nor a source for what it answered.
#[tokio::test]
async fn a_level_assembled_again_reads_only_what_it_gained() {
    let tenant = beside_sensor_1(
        vec![
            part("urn:r:1", "Room", &[("floor", link("urn:f:1", "Floor"))]),
            part("urn:f:1", "Floor", &[("room", link("urn:r:1", "Hall"))]),
        ],
        vec![
            Source::of_rooms(vec![part("urn:r:1", "Room", &[("humidity", property(60))])]),
            Source::of("Hall", vec![part("urn:r:1", "Hall", &[("level", property(9))])]),
        ],
    );
    let graph = joined(&tenant, &Join { level: 3, ..split() }, None).await;
    pretty_assertions::assert_eq!(
        shown(&graph),
        [entity("urn:f:1", &["room"]), entity("urn:r:1", &["floor", "humidity", "level"])]
    );
    pretty_assertions::assert_eq!(tenant.batches(), [["urn:r:1"], ["urn:f:1"]]);
    pretty_assertions::assert_eq!(tenant.sent(), [sent(0, &["urn:r:1"], "Room"), sent(1, &["urn:r:1"], "Hall")]);
    // The Room, the Floor, and the Room again by its further type.
    pretty_assertions::assert_eq!(tenant.coverage_reads(), 3);
}

/// The source of Halls does not answer for the Room the Floor declares one. The Room is
/// shown without that part, and the answer says that one is missing.
#[tokio::test]
async fn a_source_silent_about_a_type_declared_later_is_reported() {
    let tenant = beside_sensor_1(
        vec![
            part("urn:r:1", "Room", &[("floor", link("urn:f:1", "Floor"))]),
            part("urn:f:1", "Floor", &[("room", link("urn:r:1", "Hall"))]),
        ],
        vec![Source {
            silent: vec![1, 2, 3],
            ..Source::of("Hall", vec![part("urn:r:1", "Hall", &[("level", property(9))])])
        }],
    );
    let graph = joined(&tenant, &Join { level: 3, ..split() }, None).await;
    pretty_assertions::assert_eq!(shown(&graph), [entity("urn:f:1", &["room"]), entity("urn:r:1", &["floor"])]);
    let missing: Vec<&str> = graph.failures.iter().map(|failure| failure.id.as_str()).collect();
    pretty_assertions::assert_eq!(missing, ["urn:r:1"]);
}

/// The `objectType` is a term of the context the answer is written in.
#[tokio::test]
async fn a_declared_type_is_read_under_the_context_of_the_answer() {
    let tenant = beside_sensor_1(Vec::new(), vec![Source::of_rooms(vec![part("urn:r:1", "Room", &[("humidity", property(60))])])]);
    let context =
        ContextSpec::from_body(JsonLiteral::admit(r#"{"Room": "https://example.com/Room", "humidity": "https://example.com/humidity"}"#).expect("a context"));
    let graph = joined(&tenant, &Join { context, ..split() }, None).await;
    pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:1", &["humidity"])]);
    let types: Vec<&str> = graph.nodes[0].type_.iter().map(AsRef::as_ref).collect();
    pretty_assertions::assert_eq!(types, ["Room"], "the answer is written with the terms of its context");
}

/// Where Entities are whole, one stored here is joined as it is. A request that says
/// nothing, as a retrieval can't, takes them for what the deployment does.
#[tokio::test]
async fn an_entity_stored_here_is_asked_of_nobody_unless_entities_are_split() {
    use SplitEntitiesDefault::{Complete, Split};
    for (split_default, explicit, whole) in [
        (Complete, None, true),
        (Complete, Some(true), false),
        (Split, None, false),
        (Split, Some(false), true),
    ] {
        let sources = Sources {
            split_default,
            ..Sources::from(vec![Source::of_rooms(vec![part("urn:r:1", "Room", &[("humidity", property(60))])])])
        };
        let entities = vec![
            part("urn:s:1", "Sensor", &[("room", link("urn:r:1", "Room"))]),
            part("urn:r:1", "Room", &[("temperature", property(20))]),
        ];
        let tenant = Tenant::of(Store { entities, ..Store::default() }, sources);
        let holding = tenant.service.linked_holding(LinkedScope::of_flags(None, explicit));
        let graph = joined(&tenant, &Join { holding, ..split() }, None).await;
        let names: &[&str] = if whole { &["temperature"] } else { &["humidity", "temperature"] };
        pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:1", names)], "{split_default:?} {explicit:?}");
        pretty_assertions::assert_eq!(tenant.sent().len(), usize::from(!whole), "{split_default:?} {explicit:?}");
    }
}

/// Clause 5.5.13: an operation limited to this broker uses no registration, whatever its
/// `splitEntities` or the default of the deployment says. Room 1 is shown in the part
/// stored here, and Room 2, which a source alone holds, isn't shown and isn't missed.
#[tokio::test]
async fn a_join_limited_to_this_broker_asks_nobody() {
    for split_default in [SplitEntitiesDefault::Complete, SplitEntitiesDefault::Split] {
        for explicit in [None, Some(true), Some(false)] {
            let humid = |id: &str| part(id, "Room", &[("humidity", property(60))]);
            let sources = Sources {
                split_default,
                ..Sources::from(vec![Source::of_rooms(vec![humid("urn:r:1"), humid("urn:r:2")])])
            };
            let entities = vec![
                part("urn:s:1", "Sensor", &[("room", link("urn:r:1", "Room"))]),
                part("urn:s:2", "Sensor", &[("room", link("urn:r:2", "Room"))]),
                part("urn:r:1", "Room", &[("temperature", property(20))]),
            ];
            let tenant = Tenant::of(Store { entities, ..Store::default() }, sources);
            let holding = tenant.service.linked_holding(LinkedScope::of_flags(Some(true), explicit));
            let graph = joined(&tenant, &Join { holding, ..split() }, None).await;
            pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:1", &["temperature"])], "{split_default:?} {explicit:?}");
            pretty_assertions::assert_eq!(graph.failures, [], "{split_default:?} {explicit:?}");
            pretty_assertions::assert_eq!((tenant.sent(), tenant.coverage_reads()), (vec![], 0), "{split_default:?} {explicit:?}");
        }
    }
}

/// A Snapshot holds what it captured, so a join within one asks nobody for a further
/// part.
#[tokio::test]
async fn a_join_within_a_snapshot_asks_nobody_for_a_part() {
    let tenant = beside_sensor_1(
        vec![part("urn:r:1", "Room", &[("temperature", property(20))])],
        vec![Source::of_rooms(vec![part("urn:r:1", "Room", &[("humidity", property(60))])])],
    );
    let key = SnapshotKey::try_from(3).expect("a positive key");
    let snapshot = ContextTarget::Snapshot(SnapshotTarget::published(key, "urn:ngsi-ld:Snapshot:1".parse().expect("an identifier")));
    let graph = joined_in(&snapshot, &tenant, &split(), None).await;
    pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:1", &["temperature"])]);
    pretty_assertions::assert_eq!(tenant.sent(), []);
}

/// The Relationship of a Room to its Floor is at a source, and the Floor has a part here
/// and one at another. Each level costs a source one request, however many Entities name
/// one of it.
#[tokio::test]
async fn each_level_is_assembled_and_costs_each_source_one_request() {
    let rooms = [1, 2].map(|n| part(&format!("urn:r:{n}"), "Room", &[("floor", link("urn:f:1", "Floor"))]));
    let sensors = [(1, 1), (2, 1), (3, 2), (4, 2)];
    let sensors = sensors.map(|(n, room)| part(&format!("urn:s:{n}"), "Sensor", &[("room", link(&format!("urn:r:{room}"), "Room"))]));
    let mut entities = vec![part("urn:f:1", "Floor", &[("temperature", property(20))])];
    entities.extend(sensors);
    let tenant = Tenant::of(
        Store { entities, ..Store::default() },
        Sources::from(vec![
            Source::of_rooms(rooms.to_vec()),
            Source::of("Floor", vec![part("urn:f:1", "Floor", &[("level", property(9))])]),
        ]),
    );
    let graph = joined(&tenant, &Join { level: 2, ..split() }, None).await;
    pretty_assertions::assert_eq!(
        shown(&graph),
        [
            entity("urn:f:1", &["level", "temperature"]),
            entity("urn:r:1", &["floor"]),
            entity("urn:r:2", &["floor"]),
        ]
    );
    pretty_assertions::assert_eq!(tenant.sent(), [sent(0, &["urn:r:1", "urn:r:2"], "Room"), sent(1, &["urn:f:1"], "Floor")]);
}

/// Clause 4.5.23.1 has a Relationship without an `objectType` show "a locally stored
/// Entity". Room 1 is stored here in part, Room 2 is at the source alone, and the holder of
/// a root nested Room 3 without a type.
#[tokio::test]
async fn an_entity_stored_here_in_part_is_not_held_elsewhere() {
    let room = |n: u8| link(&format!("urn:r:{n}"), "Room");
    let at_source = |n: u8| part(&format!("urn:r:{n}"), "Room", &[("humidity", property(60))]);
    let tenant = Tenant::of(
        Store {
            entities: vec![
                part("urn:s:1", "Sensor", &[("room", room(1)), ("wing", room(2)), ("far", room(3))]),
                part("urn:r:1", "Room", &[("temperature", property(20))]),
            ],
            ..Store::default()
        },
        Sources::from(vec![Source::of_rooms(vec![at_source(1), at_source(2)])]),
    );
    let carried = [received(part("urn:r:3", "Room", &[("level", property(1))]))];
    let graph = joined(&tenant, &Join { carried: &carried, ..split() }, None).await;
    pretty_assertions::assert_eq!(graph.nodes.len(), 3);
    pretty_assertions::assert_eq!(graph.held_elsewhere, HashSet::from(["urn:r:2".parse().expect("an identifier")]));
}

/// What the holder of a root nested is one view of a Linked Entity. It stands for Room 2,
/// which nobody answers, and not for Room 1. Clause 5.7.2.4 leaves out one that has
/// expired.
#[tokio::test]
async fn a_nested_entity_stands_only_for_one_nobody_answers() {
    let room = |n: u8| link(&format!("urn:r:{n}"), "Room");
    let tenant = Tenant::of(
        Store {
            entities: vec![part("urn:s:1", "Sensor", &[("room", room(1)), ("wing", room(2)), ("far", room(3))])],
            ..Store::default()
        },
        Sources::from(vec![Source::of_rooms(vec![part("urn:r:1", "Room", &[("humidity", property(60))])])]),
    );
    let nested = |n: u8| part(&format!("urn:r:{n}"), "Room", &[("level", property(1))]);
    let mut expired = nested(3);
    expired.set_expires_at(Some("2020-01-01T00:00:00Z".parse().expect("an instant")));
    let carried = [nested(1), nested(2), expired].map(received);
    let graph = joined(&tenant, &Join { carried: &carried, ..split() }, None).await;
    pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:1", &["humidity"]), entity("urn:r:2", &["level"])]);
}

/// The holder of the root nested Room 1 under a Relationship without an `objectType`. It
/// is as it was nested as long as no Relationship crossed declares it. Wing 1 does, so its
/// source is asked for it, and it is one level away all the same.
#[tokio::test]
async fn an_entity_nested_without_an_object_type_stands_as_its_sources_answer_it() {
    let tenant = Tenant::of(
        Store {
            entities: vec![
                part("urn:s:1", "Sensor", &[("bare", undeclared("urn:r:1")), ("wing", link("urn:w:1", "Wing"))]),
                part("urn:w:1", "Wing", &[("room", link("urn:r:1", "Room"))]),
            ],
            ..Store::default()
        },
        Sources::from(vec![Source::of_rooms(vec![part("urn:r:1", "Room", &[("humidity", property(60))])])]),
    );
    let carried = [received(part("urn:r:1", "Room", &[("level", property(1))]))];
    for (level, room) in [(1, "level"), (2, "humidity")] {
        let join = Join {
            level,
            carried: &carried,
            ..split()
        };
        let graph = joined(&tenant, &join, None).await;
        pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:1", &[room]), entity("urn:w:1", &["room"])], "{level}");
    }
}

/// Clause 4.5.23.1: "Only Relationships targeting a locally stored Entity or Relationships
/// annotated with an objectType" are retrievable. Room 1 is at a source alone. The Sensor
/// names it without a type, and Wing 1, which is stored here, with one, so the Room is two
/// levels away and its Floor three.
#[tokio::test]
async fn an_entity_a_source_alone_holds_is_as_far_as_the_relationship_with_its_type() {
    let tenant = || {
        Tenant::of(
            Store {
                entities: vec![
                    part("urn:s:1", "Sensor", &[("bare", undeclared("urn:r:1")), ("wing", link("urn:w:1", "Wing"))]),
                    part("urn:w:1", "Wing", &[("room", link("urn:r:1", "Room"))]),
                    part("urn:f:1", "Floor", &[("level", property(1))]),
                ],
                ..Store::default()
            },
            Sources::from(vec![Source::of_rooms(vec![part("urn:r:1", "Room", &[("floor", link("urn:f:1", "Floor"))])])]),
        )
    };
    let every = [entity("urn:f:1", &["level"]), entity("urn:r:1", &["floor"]), entity("urn:w:1", &["room"])];
    for (level, within, requests) in [(1, &every[2..], 0), (2, &every[1..], 1), (3, &every[..], 1)] {
        let tenant = tenant();
        let graph = joined(&tenant, &Join { level, ..split() }, None).await;
        pretty_assertions::assert_eq!(shown(&graph), within, "{level} levels");
        pretty_assertions::assert_eq!(tenant.sent().len(), requests, "{level} levels");
    }
}

/// One answer asks a source for a Linked Entity once, for its `q` and its join together,
/// whichever way the filter was decided.
#[tokio::test]
async fn the_join_goes_on_from_what_the_filter_reached() {
    let tenant = || {
        beside_sensor_1(
            vec![part("urn:r:1", "Room", &[("temperature", property(20))])],
            vec![Source::of_rooms(vec![part("urn:r:1", "Room", &[("humidity", property(60))])])],
        )
    };
    let (by_the_store, in_memory) = (tenant(), tenant());
    let followed = [
        followed_by_the_store(&by_the_store, "room{humidity}>50").await,
        followed_in_memory(&in_memory, "room{humidity}>50").await,
    ];
    for (tenant, (reached, _)) in [by_the_store, in_memory].iter().zip(followed) {
        let batches = tenant.batches().len();
        let graph = joined(tenant, &split(), reached).await;
        pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:1", &["humidity", "temperature"])]);
        pretty_assertions::assert_eq!(tenant.sent(), [sent(0, &["urn:r:1"], "Room")]);
        pretty_assertions::assert_eq!(tenant.batches().len(), batches, "the store is not read for it again");
    }
}

/// A source that left the filter without its part is not asked for it again, and the
/// join says nothing the filter said.
#[tokio::test]
async fn a_source_that_failed_the_filter_is_not_asked_again() {
    let tenant = || {
        beside_sensor_1(
            vec![part("urn:r:1", "Room", &[("temperature", property(20))])],
            vec![Source {
                silent: vec![1],
                ..Source::of_rooms(vec![part("urn:r:1", "Room", &[("humidity", property(60))])])
            }],
        )
    };
    let (by_the_store, in_memory) = (tenant(), tenant());
    let followed = [
        followed_by_the_store(&by_the_store, "room{temperature}>10").await,
        followed_in_memory(&in_memory, "room{temperature}>10").await,
    ];
    for (tenant, (reached, failures)) in [by_the_store, in_memory].iter().zip(followed) {
        pretty_assertions::assert_eq!(failures.len(), 1);
        let graph = joined(tenant, &split(), reached).await;
        pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:1", &["temperature"])]);
        pretty_assertions::assert_eq!(graph.failures, []);
        pretty_assertions::assert_eq!(tenant.sent().len(), 1);
    }
}

/// The filter crosses the `room` of Sensor 1 and the join its `floor` too, which declares
/// the same Room a Hall. The Room gains the part of the Halls, and the source of the Rooms
/// is not asked again.
#[tokio::test]
async fn the_join_adds_the_part_a_relationship_of_its_own_leads_to() {
    let tenant = Tenant::of(
        Store {
            entities: vec![part(
                "urn:s:1",
                "Sensor",
                &[("room", link("urn:r:1", "Room")), ("floor", link("urn:r:1", "Hall"))],
            )],
            ..Store::default()
        },
        Sources::from(vec![
            Source::of_rooms(vec![part("urn:r:1", "Room", &[("humidity", property(60))])]),
            Source::of("Hall", vec![part("urn:r:1", "Hall", &[("level", property(9))])]),
        ]),
    );
    let (reached, _) = followed_by_the_store(&tenant, "room{humidity}>50").await;
    let graph = joined(&tenant, &split(), reached).await;
    pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:1", &["humidity", "level"])]);
    pretty_assertions::assert_eq!(tenant.sent(), [sent(0, &["urn:r:1"], "Room"), sent(1, &["urn:r:1"], "Hall")]);
}

/// Clause 4.5.5.3: of two instances the newer is shown, with its own times (clause 4.8).
/// The Entity has those of the first of its holders, as one a query answers does: the
/// store for Room 1 and the source for Room 2.
#[tokio::test]
async fn an_assembled_entity_shows_the_newer_instance_and_the_times_of_its_first_holder() {
    let year = |year: u16| format!("{year}-01-01T00:00:00Z").parse::<SystemInstant>().expect("an instant").get();
    let warm = |id: &str, degrees: i64, year: u16| modified(part(id, "Room", &[("temperature", property(degrees))]), year);
    let of_the_source = EntitySystemTimes {
        created_at: Some(year(2023)),
        modified_at: Some(year(2025)),
        deleted_at: None,
    };
    let tenant = Tenant::of(
        Store {
            entities: vec![
                part("urn:s:1", "Sensor", &[("room", link("urn:r:1", "Room")), ("wing", link("urn:r:2", "Room"))]),
                warm("urn:r:1", 20, 2024),
            ],
            ..Store::default()
        },
        Sources::from(vec![Source {
            system_times: of_the_source,
            ..Source::of_rooms(vec![warm("urn:r:1", 35, 2025), warm("urn:r:2", 35, 2025)])
        }]),
    );
    let timed = Join {
        sys_attrs: SysAttrsInclusion::Include,
        ..split()
    };
    let timed = joined(&tenant, &timed, None).await;
    let bare = joined(&tenant, &split(), None).await;
    let of_the_store = EntitySystemTimes {
        created_at: Some(year(1970)),
        modified_at: Some(year(1970)),
        deleted_at: None,
    };
    for (id, times) in [("urn:r:1", of_the_store), ("urn:r:2", of_the_source)] {
        let room: Identifier = id.parse().expect("an identifier");
        pretty_assertions::assert_eq!(value(&timed, id, "temperature"), 35);
        pretty_assertions::assert_eq!(EntitySystemTimes::of(&timed.nodes[&room]), times);
        assert!(EntitySystemTimes::of(&bare.nodes[&room]).is_empty());
        let written = |graph: &LinkedGraph<Entity>| sonic_rs::to_string(&graph.nodes[&room]).expect("the Room writes");
        assert!(
            written(&timed).contains(r#""type":"Property","value":35,"createdAt":"2025-01-01T00:00:00"#),
            "{}",
            written(&timed)
        );
        assert!(!written(&bare).contains("modifiedAt"), "{}", written(&bare));
    }
}

/// Clauses 4.5.5.3 and 5.7.2.4: an instance and a part whose `expiresAt` has passed are
/// left out.
#[tokio::test]
async fn an_expired_part_is_not_joined() {
    let mut expired = part("urn:r:1", "Room", &[("level", property(1))]);
    expired.set_expires_at(Some("2020-01-01T00:00:00Z".parse().expect("an instant")));
    let tenant = beside_sensor_1(
        vec![part("urn:r:1", "Room", &[("temperature", property(20))])],
        vec![
            Source::of_rooms(vec![part(
                "urn:r:1",
                "Room",
                &[("humidity", property(60)), ("wing", until(property(1), "2020-01-01T00:00:00Z"))],
            )]),
            Source::of_rooms(vec![expired]),
        ],
    );
    let graph = joined(&tenant, &split(), None).await;
    pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:1", &["humidity", "temperature"])]);
}

/// Clause 4.5.23 degrades a join. A source that does not answer, a store that can't be
/// read for its registrations and more Entities than one request gathers for a filter
/// (three here) refuse none, and the first two are reported.
#[tokio::test]
async fn a_join_shows_the_parts_there_are() {
    let silent = Source {
        silent: vec![1],
        ..Source::of_rooms(vec![part("urn:r:1", "Room", &[("humidity", property(60))])])
    };
    let stored = || vec![part("urn:r:1", "Room", &[("temperature", property(20))])];
    let mut unread = Sources::from(vec![Source::of_rooms(Vec::new())]);
    unread.registrations = RegistrationReads::Refused;
    let unread_tenant = {
        let mut entities = vec![part("urn:s:1", "Sensor", &[("room", link("urn:r:1", "Room"))])];
        entities.extend(stored());
        Tenant::of(Store { entities, ..Store::default() }, unread)
    };
    for tenant in [beside_sensor_1(stored(), vec![silent]), unread_tenant] {
        let graph = joined(&tenant, &split(), None).await;
        pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:1", &["temperature"])]);
        let failed: Vec<&str> = graph.failures.iter().map(|failure| failure.id.as_str()).collect();
        pretty_assertions::assert_eq!(failed, ["urn:r:1"]);
    }

    let numbers = 1..=5;
    let sensor = |n: i32| part(&format!("urn:s:{n}"), "Sensor", &[("room", link(&format!("urn:r:{n}"), "Room"))]);
    let room = |n: i32| part(&format!("urn:r:{n}"), "Room", &[("humidity", property(60))]);
    let many = Tenant::of(
        Store {
            entities: numbers.clone().map(sensor).collect(),
            ..Store::default()
        },
        Sources::from(vec![Source::of_rooms(numbers.map(room).collect())]),
    );
    let refused = many
        .service
        .source_held_hops(&ContextTarget::Live, &compiled(&named("room{humidity}>50")), SplitEntities::Split)
        .await;
    assert!(matches!(refused, Err(EntityError::LinkedTargets(_))));
    let graph = joined(&many, &split(), None).await;
    pretty_assertions::assert_eq!(graph.nodes.len(), 5);
    pretty_assertions::assert_eq!(graph.failures, []);
}

/// Table 4.20-1: a source that advertises `retrieveEntity` and no query is asked for one
/// Entity at a time, by the `q` of an answer and its join alike. The join asks both
/// sources for the Entity the `q` did not reach alone.
#[tokio::test]
async fn a_source_that_offers_no_query_is_asked_for_each_linked_entity_once() {
    let tenant = || {
        let part_of = |n: u8, name: &str| part(&format!("urn:r:{n}"), "Room", &[(name, property(60))]);
        Tenant::of(
            Store {
                entities: vec![
                    part("urn:s:1", "Sensor", &[("room", link("urn:r:1", "Room")), ("wing", link("urn:r:2", "Room"))]),
                    part_of(1, "temperature"),
                ],
                ..Store::default()
            },
            Sources::from(vec![
                Source::of_rooms(vec![part_of(1, "humidity")]),
                Source::of_rooms(vec![part_of(1, "level"), part_of(2, "level")]).retrieved(),
            ]),
        )
    };
    let whole = [entity("urn:r:1", &["humidity", "level", "temperature"]), entity("urn:r:2", &["level"])];

    let unfiltered = tenant();
    let graph = joined(&unfiltered, &split(), None).await;
    pretty_assertions::assert_eq!(shown(&graph), whole);
    let retrieved = [sent(1, &["urn:r:1"], "Room"), sent(1, &["urn:r:2"], "Room")];
    pretty_assertions::assert_eq!(unfiltered.sent()[1..], retrieved);

    let filtered = tenant();
    let (reached, _) = followed_by_the_store(&filtered, "room{humidity}>50").await;
    pretty_assertions::assert_eq!(filtered.sent(), [sent(0, &["urn:r:1"], "Room"), sent(1, &["urn:r:1"], "Room")]);
    let graph = joined(&filtered, &split(), reached).await;
    pretty_assertions::assert_eq!(shown(&graph), whole);
    pretty_assertions::assert_eq!(filtered.sent()[2..], [sent(0, &["urn:r:2"], "Room"), sent(1, &["urn:r:2"], "Room")]);
}

/// The requests the source of `tenant` was sent, those by one type first.
fn requests(tenant: &Tenant) -> Vec<SentRequest> {
    let mut sent = tenant.sent_in_order();
    sent.sort_by_key(|request| (request.types.len(), request.ids.clone()));
    sent
}

/// The request the source is sent for the entities `ids` of the types `kinds`.
fn sent_for(ids: &[&str], kinds: &[&str]) -> SentRequest {
    SentRequest {
        types: kinds.iter().map(|kind| format!("https://example.com/{kind}")).collect(),
        ..sent(0, ids, "Room")
    }
}

/// Clause 5.12: one request names both types, and the source answers that it holds Room
/// 1 as a Hall. The second level of the join declares Room 1 one, so the part is shown.
/// The source is asked for neither Room again, whether the join or the filter before it
/// had it asked, and whether or not it would answer once more.
#[tokio::test]
async fn a_join_shows_the_part_a_source_answered_by_the_type_of_another_entity() {
    let q = "room{level}>5|floor{level}>5";
    for silent in [Vec::new(), vec![2]] {
        let tenant = || {
            two_that_change_types(vec![Source {
                silent: silent.clone(),
                ..Source::of_each(&["Room", "Hall"], vec![part("urn:r:1", "Hall", &[("humidity", property(60))])])
            }])
        };
        let (unfiltered, by_the_store, in_memory) = (tenant(), tenant(), tenant());
        let left = [None, followed_by_the_store(&by_the_store, q).await.0, followed_in_memory(&in_memory, q).await.0];
        for (tenant, reached) in [unfiltered, by_the_store, in_memory].iter().zip(left) {
            let after = if reached.is_some() { "after a filter" } else { "alone" };
            let graph = joined(tenant, &Join { level: 2, ..split() }, reached).await;
            pretty_assertions::assert_eq!(
                shown(&graph),
                [entity("urn:r:1", &["humidity", "wing"]), entity("urn:r:2", &["wing"])],
                "{after}"
            );
            pretty_assertions::assert_eq!(graph.failures, []);
            pretty_assertions::assert_eq!(requests(tenant), [sent_for(&["urn:r:1", "urn:r:2"], &["Hall", "Room"])], "{after}");
        }
    }
}

/// A part answered by a type no Relationship of the join declares is not shown.
#[tokio::test]
async fn a_join_leaves_out_the_part_of_a_type_nobody_declares() {
    let tenant = two_that_change_types(vec![Source::of_each(
        &["Room", "Hall"],
        vec![part("urn:r:1", "Hall", &[("humidity", property(60))])],
    )]);
    let graph = joined(&tenant, &split(), None).await;
    pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:1", &["wing"]), entity("urn:r:2", &["wing"])]);
}

/// A retrieval names one Entity and its own types. The source that holds Room 1 as both
/// answered its part, so the type the second level declares leads to nothing further. It
/// said that it holds no Room 2 as a Hall and is asked for it as a Room, once. A
/// retrieval that failed says nothing, so Room 1 is asked for by the further type too.
#[tokio::test]
async fn a_retrieved_entity_is_asked_for_again_only_by_a_type_that_was_not_answered() {
    let q = "room{level}>5|floor{level}>5";
    let mut both = part("urn:r:1", "Hall", &[("humidity", property(60))]);
    both.types_mut().extend(["https://example.com/Room".parse().expect("a type")]);
    let (first, second) = (sent_for(&["urn:r:1"], &["Room"]), sent_for(&["urn:r:2"], &["Hall"]));
    let further = |id: &str| sent_for(&[id], &["Hall", "Room"]);
    for (silent, expected) in [
        (Vec::new(), vec![first.clone(), second.clone(), further("urn:r:2")]),
        (vec![1], vec![first, second, further("urn:r:1"), further("urn:r:2")]),
    ] {
        for filtered in [false, true] {
            let source = Source {
                silent: silent.clone(),
                ..Source::of_each(&["Room", "Hall"], vec![both.clone()])
            };
            let tenant = two_that_change_types(vec![source.retrieved()]);
            let reached = if filtered { followed_by_the_store(&tenant, q).await.0 } else { None };
            let graph = joined(&tenant, &Join { level: 2, ..split() }, reached).await;
            pretty_assertions::assert_eq!(
                shown(&graph)[0],
                entity("urn:r:1", &["humidity", "wing"]),
                "{silent:?}, after a filter: {filtered}"
            );
            pretty_assertions::assert_eq!(requests(&tenant), expected, "{silent:?}, after a filter: {filtered}");
        }
    }
}

/// The registration has a block for Rooms and one for Halls. The second level of the join
/// declares Room 1 a Hall and Room 2 a Room, so each block is asked by once more, and a
/// retrieval of the one names no block the other alone is due at.
#[tokio::test]
async fn a_retrieval_is_made_by_the_blocks_its_own_entity_is_due_at() {
    let source = Source {
        blocks: vec![block("Room"), block("Hall")],
        ..Source::of_rooms(Vec::new()).retrieved()
    };
    let tenant = two_that_change_types(vec![source]);
    joined(&tenant, &Join { level: 2, ..split() }, None).await;
    let expected = [("urn:r:1", "Room"), ("urn:r:1", "Hall"), ("urn:r:2", "Hall"), ("urn:r:2", "Room")];
    pretty_assertions::assert_eq!(requests(&tenant), expected.map(|(id, kind)| sent_for(&[id], &[kind])));
}

/// The filter crosses a Relationship the join does not, which declares Room 1 a Hall. It
/// is one Entity in the answer, so the join shows the parts of both sources of Halls,
/// whichever way they are asked, and asks nobody again.
#[tokio::test]
async fn a_join_shows_the_parts_of_a_type_the_filter_alone_crossed() {
    let tenant = || {
        Tenant::of(
            Store {
                entities: vec![
                    part("urn:s:1", "Sensor", &[("room", link("urn:r:1", "Room")), ("far", link("urn:x:4", "Station"))]),
                    part("urn:x:4", "Station", &[("floor", link("urn:r:1", "Hall"))]),
                ],
                ..Store::default()
            },
            Sources::from(vec![
                Source::of("Hall", vec![part("urn:r:1", "Hall", &[("humidity", property(60))])]),
                Source::of("Hall", vec![part("urn:r:1", "Hall", &[("level", property(9))])]).retrieved(),
            ]),
        )
    };
    let (by_the_store, in_memory) = (tenant(), tenant());
    let left = [
        followed_by_the_store(&by_the_store, "far{floor{humidity}}>50").await.0,
        followed_in_memory(&in_memory, "far{floor{humidity}}>50").await.0,
    ];
    for (tenant, reached) in [by_the_store, in_memory].iter().zip(left) {
        let graph = joined(tenant, &split(), reached).await;
        pretty_assertions::assert_eq!(shown(&graph)[0], entity("urn:r:1", &["humidity", "level"]));
        pretty_assertions::assert_eq!(tenant.sent(), [sent(0, &["urn:r:1"], "Hall"), sent(1, &["urn:r:1"], "Hall")]);
    }
}

/// The source that offers the retrieval of Room 1 alone has a newer temperature than the
/// one stored here. The filter is decided on it, and the join shows it.
#[tokio::test]
async fn a_join_shows_the_entity_the_filter_of_its_answer_was_decided_on() {
    let warm = |degrees: i64, year: u16| modified(part("urn:r:1", "Room", &[("temperature", property(degrees))]), year);
    for by in DecidedBy::ALL {
        for (q, answers) in [("room{temperature}>30", &[][..]), ("room{temperature}<30", &["urn:s:1"])] {
            let tenant = beside_sensor_1(vec![warm(35, 2024)], vec![Source::of_rooms(vec![warm(5, 2025)]).retrieved()]);
            let answered = by.answered(&tenant, q, &compiled(&named(q))).await.expect("the filter is decided");
            pretty_assertions::assert_eq!(answered, answers, "{q} by {by:?}");
            pretty_assertions::assert_eq!(tenant.sent(), [sent(0, &["urn:r:1"], "Room")]);
            pretty_assertions::assert_eq!(value(&joined(&tenant, &split(), None).await, "urn:r:1", "temperature"), 5);
        }
    }
}

/// Sensor 41, the one in the answer, names Room 40 as a Hall by a Relationship the filter
/// doesn't cross, and the source of Halls holds it. Sensor 40 names it as a Room, which an
/// auxiliary source alone is registered for, by the one the filter crosses. The Entity
/// exists, and it is a Room by what the filter crossed, so the auxiliary source adds to it,
/// however many Rooms nobody holds are listed before it. The hop is asked for it by one
/// statement where it left the Room out, and by none where its first page named it.
#[tokio::test]
async fn a_type_the_filter_left_out_of_its_listing_leads_the_join_to_the_auxiliary_source() {
    for (before_it, further) in [(0, 0), (5, 1)] {
        let nobodys = |n: u8| part(&format!("urn:s:{n}"), "Sensor", &[("room", link(&format!("urn:r:{n}"), "Room"))]);
        let mut entities: Vec<EntityState> = (10..10 + before_it).map(nobodys).collect();
        entities.push(part("urn:s:40", "Sensor", &[("room", link("urn:r:40", "Room"))]));
        entities.push(part("urn:s:41", "Sensor", &[("wing", link("urn:r:40", "Hall")), ("level", property(9))]));
        let tenant = Tenant::of(
            Store { entities, ..Store::default() },
            Sources::from(vec![
                Source::of("Hall", vec![part("urn:r:40", "Hall", &[("temperature", property(20))])]),
                Source::of_each(&["Room"], vec![part("urn:r:40", "Room", &[("humidity", property(60))])]).auxiliary(),
            ]),
        );
        let (reached, _) = followed_by_the_store(&tenant, "room{humidity}>70|level>5").await;
        let listed = tenant.listed().len();
        let of_the_last = Join {
            sensors: "urn:s:41",
            ..split()
        };
        let graph = joined(&tenant, &of_the_last, reached).await;
        pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:40", &["humidity", "temperature"])], "{before_it} before it");
        pretty_assertions::assert_eq!(tenant.listed().len() - listed, further, "{before_it} before it");
    }
}

/// What a listing left out leads to no source at all here, so no Entity of the join is
/// asked about, neither the Room at the source of Halls nor the one stored here.
#[tokio::test]
async fn a_join_lists_nothing_for_a_type_that_leads_to_nobody() {
    let nobodys = |n: u8| part(&format!("urn:s:{n}"), "Sensor", &[("room", link(&format!("urn:r:{n}"), "Room"))]);
    let mut entities: Vec<EntityState> = (10..15).map(nobodys).collect();
    entities.extend([
        part("urn:s:41", "Sensor", &[("wing", link("urn:r:40", "Hall")), ("room", link("urn:r:50", "Room"))]),
        part("urn:r:50", "Room", &[]),
    ]);
    let halls = Source::of("Hall", vec![part("urn:r:40", "Hall", &[("temperature", property(20))])]);
    let tenant = Tenant::of(Store { entities, ..Store::default() }, Sources::from(vec![halls]));
    let (reached, _) = followed_by_the_store(&tenant, "room{humidity}>70").await;
    let listed = tenant.listed().len();
    let of_the_last = Join {
        sensors: "urn:s:41",
        ..split()
    };
    let graph = joined(&tenant, &of_the_last, reached).await;
    pretty_assertions::assert_eq!(shown(&graph), [entity("urn:r:40", &["temperature"]), entity("urn:r:50", &[])]);
    pretty_assertions::assert_eq!(tenant.listed().len(), listed);
}

/// The Relationship of Room 41 stored here declares Floor 40 a Floor, and the newer one of
/// its source, which takes its place, a Hall. So nothing the filter crossed declares it a
/// Floor, and the auxiliary source of these adds nothing to it. The Floors nobody holds
/// are listed first, so the hop left their type out.
#[tokio::test]
async fn a_relationship_that_does_not_stand_leads_the_join_to_no_auxiliary_source() {
    let naming = |n: u8, room: EntityState| [part(&format!("urn:s:{n}"), "Sensor", &[("room", link(&format!("urn:r:{n}"), "Room"))]), room];
    let onto = |n: u8, floor: u8, kind: &str| part(&format!("urn:r:{n}"), "Room", &[("floor", link(&format!("urn:f:{floor}"), kind))]);
    let mut entities: Vec<EntityState> = (10..15).flat_map(|n| naming(n, onto(n, n, "Floor"))).collect();
    entities.extend(naming(41, modified(onto(41, 40, "Floor"), 2024)));
    let tenant = Tenant::of(
        Store { entities, ..Store::default() },
        Sources {
            limit: NonZeroU32::new(10).expect("a positive limit"),
            ..Sources::from(vec![
                Source::of_rooms(vec![modified(onto(41, 40, "Hall"), 2025)]),
                Source::of("Hall", vec![part("urn:f:40", "Hall", &[("temperature", property(20))])]),
                Source::of_each(&["Floor"], vec![part("urn:f:40", "Floor", &[("humidity", property(60))])]).auxiliary(),
            ])
        },
    );
    let (reached, _) = followed_by_the_store(&tenant, "room{floor{humidity}}>70").await;
    let listed = tenant.listed().len();
    let of_the_last = Join {
        sensors: "urn:s:41",
        level: 2,
        ..split()
    };
    let graph = joined(&tenant, &of_the_last, reached).await;
    pretty_assertions::assert_eq!(shown(&graph), [entity("urn:f:40", &["temperature"]), entity("urn:r:41", &["floor"])]);
    pretty_assertions::assert_eq!(
        tenant.listed().len() - listed,
        1,
        "the hop is asked for the Floor and not for the Room stored here"
    );
}
