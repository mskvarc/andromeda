//! Clauses 4.3.6.7 and 5.7.2.4: with split Entities a hop of `q` reads a linked
//! Entity from the part stored here and those of every source registered for
//! it. The verdict is the same where the store decides the filter, told what the
//! sources hold, and where the memory decides it over the merged entities.

use crate::{
    error::EntityError,
    port::split_target::SplitTarget,
    query::{
        answer_list::AnswerList,
        hop_tenant_test_double::{SentRequest, Source, Sources, Store, Tenant, block, block_of_attributes, compiled, expanded, received, sensor, state},
        linked_filter_states::standing,
        pending_step::chains_of,
        remote_linked::RemoteLinkedEntitySource,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::split_entities::SplitEntities;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::{admission::LinkedOperation, filter_hops::FilterHops};
use andromeda_ngsi_ld_entity::{entity_state::EntityState, queried::linked_states::LinkedStates};
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier, time::system_instant::SystemInstant};
use andromeda_ngsi_ld_query::{
    filter::{Filter, compilation::admit_q_filter, language_targeting::LanguageTargeting, reading::source_held_targets::TargetHolders},
    name_stage::Written,
};
use andromeda_ngsi_ld_query_evaluation::{q::filter_run::filter_holds, queried_entity::linked_entities::TargetDeclaration};
use andromeda_ngsi_ld_representation::{join_mode::JoinMode, linked_resolution_failure::LinkedResolutionFailure};
use andromeda_ngsi_ld_request::{deferred_split_filters::DeferredSplitFilters, error::ParameterError};
use chrono::Utc;
use sonic_rs::{Value, json};
use std::{num::NonZeroU32, slice::from_ref, sync::Arc};

const ROOM: Option<&str> = Some("https://example.com/Room");

/// `q` with the names of the tests' Attributes written as the IRIs they are.
fn named(q: &str) -> String {
    ["room", "temperature", "humidity", "floor", "level", "wing", "far", "bare"]
        .iter()
        .fold(q.to_owned(), |q, name| q.replace(name, &format!("\"https://example.com/{name}\"")))
}

fn property(value: i64) -> Value {
    json!({"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": value}]})
}

/// `instance` valid until `at`.
fn until(mut instance: Value, at: &str) -> Value {
    instance["https://uri.etsi.org/ngsi-ld/expiresAt"] = date_time(at);
    instance
}

/// `instance` observed at `at`.
fn observed(mut instance: Value, at: &str) -> Value {
    instance["https://uri.etsi.org/ngsi-ld/observedAt"] = date_time(at);
    instance
}

fn date_time(at: &str) -> Value {
    json!([{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": at}])
}

/// The part of the entity `id` of `entity_type` holding `attributes`.
fn part(id: &str, entity_type: &str, attributes: &[(&str, Value)]) -> EntityState {
    let mut document = json!({"@id": id, "@type": [format!("https://example.com/{entity_type}")]});
    for (name, instance) in attributes {
        document[format!("https://example.com/{name}").as_str()] = json!([instance.clone()]);
    }
    state(&json!([document]))
}

/// A Relationship to the Floor `id`, declared of its type.
fn floor(id: &str) -> Value {
    link(id, "Floor")
}

/// A Relationship to `id`, declared of `object_type`.
fn link(id: &str, object_type: &str) -> Value {
    json!({
        "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
        "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": id}],
        "https://uri.etsi.org/ngsi-ld/hasObjectType": [{"@id": format!("https://example.com/{object_type}")}]
    })
}

/// The Sensor `id` holding `attributes`.
fn sensing(id: &str, attributes: &[(&str, Value)]) -> EntityState {
    part(id, "Sensor", attributes)
}

fn room(id: &str, attributes: &[(&str, Value)]) -> EntityState {
    part(id, "Room", attributes)
}

/// `state`, every instance of it modified in `year`.
fn modified(mut state: EntityState, year: u16) -> EntityState {
    let at: SystemInstant = format!("{year}-01-01T00:00:00Z").parse().expect("an instant");
    state.stamp_attribute_instants(None, at);
    state
}

/// Room 1 with its `temperature` here and its `humidity` at a source, Room 2 at
/// a source alone, Room 3 here with both, Room 4 with its `temperature` here and
/// its `floor` at a source, which holds Floor 1, and Room 5 here on Floor 2, whose
/// `level` is at a source. Sensors 1 to 4 and 7 are in a Room each, declared of
/// its type, Sensors 5 and 6 in Rooms 1 and 2 without an `objectType`.
fn rooms_in_parts() -> Tenant {
    let (warm, humid) = (("temperature", property(20)), ("humidity", property(60)));
    Tenant::of(
        Store {
            entities: vec![
                room("urn:r:1", from_ref(&warm)),
                room("urn:r:3", &[warm.clone(), humid.clone()]),
                room("urn:r:4", &[warm]),
                room("urn:r:5", &[("floor", floor("urn:f:2"))]),
                part("urn:f:2", "Floor", &[]),
                sensor("urn:s:1", "urn:r:1", ROOM),
                sensor("urn:s:2", "urn:r:2", ROOM),
                sensor("urn:s:3", "urn:r:3", ROOM),
                sensor("urn:s:4", "urn:r:4", ROOM),
                sensor("urn:s:5", "urn:r:1", None),
                sensor("urn:s:6", "urn:r:2", None),
                sensor("urn:s:7", "urn:r:5", ROOM),
            ],
            ..Store::default()
        },
        up_to_ten(vec![
            Source::of_rooms(vec![
                room("urn:r:1", from_ref(&humid)),
                room("urn:r:2", &[humid]),
                room("urn:r:4", &[("floor", floor("urn:f:1"))]),
            ]),
            Source::of(
                "Floor",
                vec![
                    part("urn:f:1", "Floor", &[("level", property(9))]),
                    part("urn:f:2", "Floor", &[("level", property(8))]),
                ],
            ),
        ]),
    )
}

/// Room 1 held as `stored` says here and as `sources` say there, which Sensor 1
/// names with an `objectType` and Sensor 2 without.
fn one_room(stored: Vec<EntityState>, sources: Sources) -> Tenant {
    let mut entities = vec![sensor("urn:s:1", "urn:r:1", ROOM), sensor("urn:s:2", "urn:r:1", None)];
    entities.extend(stored);
    Tenant::of(Store { entities, ..Store::default() }, sources)
}

/// One source registered for Rooms, holding `entities`.
fn holding(entities: Vec<EntityState>) -> Sources {
    Sources::from(vec![Source::of_rooms(entities)])
}

/// `sources`, asked for ten targets at most.
fn up_to_ten(sources: Vec<Source>) -> Sources {
    Sources {
        limit: NonZeroU32::new(10).expect("a positive limit"),
        ..Sources::from(sources)
    }
}

fn numbers<'i>(ids: impl Iterator<Item = &'i str>) -> Vec<u8> {
    let mut numbers: Vec<u8> = ids
        .filter_map(|id| id.strip_prefix("urn:s:"))
        .map(|number| number.parse().expect("the number of a Sensor"))
        .collect();
    numbers.sort_unstable();
    numbers
}

/// The Sensors `q` holds for as the store decides it: by the filter it is told
/// to run, over the entities it stores.
async fn selected_by_the_store(tenant: &Tenant, q: &str) -> Result<Vec<u8>, EntityError> {
    let compiled = Arc::new(compiled(&named(q)));
    let hops = tenant.service.source_held_hops(&ContextTarget::Live, &compiled, SplitEntities::Split).await?;
    let compiled = hops.applied_to(compiled);
    let now = Utc::now();
    let mut stored = LinkedStates::new();
    for held in tenant.store.entities.iter().filter(|held| !held.expired_at(now)) {
        stored.insert(standing(Arc::new(held.clone()), now));
    }
    let q = compiled.selection.q.as_ref().expect("the query keeps its filter");
    let selected = tenant.store.entities.iter().filter(|entity| filter_holds(q.reading(), *entity, &stored));
    Ok(numbers(selected.map(|entity| entity.id().as_str())))
}

/// The Sensors `q` holds for as the memory decides it, over the merged ones.
async fn selected_in_memory(tenant: &Tenant, q: &str) -> Result<Vec<u8>, EntityError> {
    let hops = FilterHops::new(LinkedOperation::QueryEntities, Some(JoinMode::Inline), NonZeroU32::new(4));
    let q = named(q).parse::<Filter<Written>>().expect("q parses");
    let deferred = DeferredSplitFilters {
        q: Some(admit_q_filter::<ParameterError, _>(&q, tenant.service.filter_admission(), &hops).expect("the filter is admitted")),
        ..DeferredSplitFilters::default()
    };
    let sensors: Vec<ReceivedState> = tenant
        .store
        .entities
        .iter()
        .filter(|entity| entity.id().as_str().starts_with("urn:s:"))
        .cloned()
        .map(received)
        .collect();
    let answered = tenant
        .service
        .answer_gathered(
            &ContextTarget::Live,
            sensors,
            &deferred,
            AnswerList::UNRESTRICTED,
            &ContextSpec::core_only(),
            LanguageTargeting::Specification,
        )
        .await?;
    Ok(numbers(answered.entities.iter().map(|entity| entity.state.id().as_str())))
}

/// Both ways of deciding `q` over the tenant `tenant` makes select `sensors`.
async fn assert_selected(tenant: impl Fn() -> Tenant, q: &str, sensors: &[u8]) {
    let by_the_store = selected_by_the_store(&tenant(), q).await.expect("the hops are followed");
    pretty_assertions::assert_eq!(by_the_store, sensors, "{q} as the store decides it");
    let in_memory = selected_in_memory(&tenant(), q).await.expect("the filter is decided");
    pretty_assertions::assert_eq!(in_memory, sensors, "{q} as the memory decides it");
}

fn ids(names: &[&str]) -> Vec<String> {
    names.iter().map(ToString::to_string).collect()
}

/// One source registered for each of the types `kinds` names, holding `entities`.
fn registered_for(kinds: &[&str], entities: Vec<EntityState>) -> Sources {
    up_to_ten(vec![Source {
        blocks: kinds.iter().map(|kind| block(kind)).collect(),
        ..Source::of_rooms(entities)
    }])
}

/// Rooms 1 and 3 stored here with a `temperature` of 35, and held as Halls at a
/// source registered for Halls and Wings and for no Room: Room 1 with a newer
/// `temperature` of 20 and a `humidity`, Room 3 with a `humidity` and a `wing`
/// whose `level` is there too. Sensor 1 names Room 1 as a Room, Sensor 2 as a Hall
/// and Sensor 5 as nothing, Sensor 3 names Room 3 as a Room, and Sensor 4 a
/// Station stored here that names Room 3 as a Hall.
fn rooms_held_as_halls() -> Tenant {
    let warm = |id: &str| modified(room(id, &[("temperature", property(35))]), 2024);
    Tenant::of(
        Store {
            entities: vec![
                warm("urn:r:1"),
                warm("urn:r:3"),
                part("urn:x:4", "Station", &[("floor", link("urn:r:3", "Hall"))]),
                sensing("urn:s:1", &[("room", link("urn:r:1", "Room"))]),
                sensing("urn:s:2", &[("floor", link("urn:r:1", "Hall"))]),
                sensing("urn:s:3", &[("room", link("urn:r:3", "Room"))]),
                sensing("urn:s:4", &[("far", link("urn:x:4", "Station"))]),
                sensing("urn:s:5", &[("bare", undeclared("urn:r:1"))]),
            ],
            ..Store::default()
        },
        registered_for(
            &["Hall", "Wing"],
            vec![
                modified(part("urn:r:1", "Hall", &[("temperature", property(20)), ("humidity", property(60))]), 2025),
                part("urn:r:3", "Hall", &[("humidity", property(60)), ("wing", link("urn:f:3", "Wing"))]),
                part("urn:f:3", "Wing", &[("level", property(9))]),
            ],
        ),
    )
}

/// A Relationship to `id` that declares it of no type.
fn undeclared(id: &str) -> Value {
    json!({"@type": ["https://uri.etsi.org/ngsi-ld/Relationship"], "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": id}]})
}

/// A Room is judged by all its parts, two hops of one filter by the same whole,
/// and one only a source holds through an annotated Relationship alone.
#[tokio::test]
async fn a_linked_entity_in_parts_is_judged_by_all_of_them() {
    for (q, sensors) in [
        ("room{humidity}>50", &[1, 2, 3, 5][..]),
        ("room{temperature}<30", &[1, 3, 4, 5]),
        ("room{temperature}<30;room{humidity}>50", &[1, 3, 5]),
        ("room{temperature}>30|room{humidity}>50", &[1, 2, 3, 5]),
        ("room{humidity}", &[1, 2, 3, 5]),
        ("room{floor{level}}>5", &[4, 7]),
        ("room{floor{level}}>8", &[4]),
        ("room{floor{level}}<9", &[7]),
        ("room{floor{level}}<5", &[]),
        ("room{floor}==\"urn:f:1\"", &[4]),
    ] {
        assert_selected(rooms_in_parts, q, sensors).await;
    }
}

/// A hop goes on from what the one before reached, whoever holds it: from the
/// part of a Room at a source to a Floor stored here alone, and from there to a
/// Floor a source alone holds.
#[tokio::test]
async fn each_hop_goes_on_from_the_whole_the_one_before_reached() {
    let tenant = || {
        one_room(
            vec![room("urn:r:1", &[]), part("urn:f:1", "Floor", &[("floor", floor("urn:f:2"))])],
            registered_for(
                &["Room", "Floor"],
                vec![
                    room("urn:r:1", &[("floor", floor("urn:f:1"))]),
                    part("urn:f:2", "Floor", &[("level", property(9))]),
                ],
            ),
        )
    };
    assert_selected(tenant, "room{floor{floor{level}}}>5", &[1, 2]).await;
    assert_selected(tenant, "room{floor{floor{level}}}<5", &[]).await;
}

/// Clause 4.5.5.3: of two instances the newer is the Entity's, whoever holds it.
/// The part stored here says yes where the whole says no, and the other way
/// round.
#[tokio::test]
async fn the_newer_instance_decides_whoever_holds_it() {
    let warm_here = |here: u16, there: u16| {
        move || {
            one_room(
                vec![modified(room("urn:r:1", &[("temperature", property(35))]), here)],
                holding(vec![modified(room("urn:r:1", &[("temperature", property(20))]), there)]),
            )
        }
    };
    assert_selected(warm_here(2024, 2025), "room{temperature}>30", &[]).await;
    assert_selected(warm_here(2024, 2025), "room{temperature}<30", &[1, 2]).await;
    assert_selected(warm_here(2025, 2024), "room{temperature}>30", &[1, 2]).await;
    assert_selected(warm_here(2025, 2024), "room{temperature}<30", &[]).await;
}

/// Clause 4.22: a part past its `expiresAt` is no part, whoever holds it. Without
/// the one stored here the Room is a source's alone, and only an annotated
/// Relationship reaches it.
#[tokio::test]
async fn an_expired_part_is_left_out_of_the_whole() {
    let expired = |mut entity: Value| {
        entity["https://uri.etsi.org/ngsi-ld/expiresAt"] = date_time("2020-01-01T00:00:00Z");
        entity
    };
    let warm = |id: &str, name: &str, value: i64| {
        let mut document = json!({"@id": id, "@type": ["https://example.com/Room"]});
        document[format!("https://example.com/{name}").as_str()] = json!([property(value)]);
        document
    };
    let part_of = |document: Value| state(&json!([document]));
    let stored_expired = || {
        one_room(
            vec![part_of(expired(warm("urn:r:1", "temperature", 35)))],
            holding(vec![part_of(warm("urn:r:1", "humidity", 60))]),
        )
    };
    assert_selected(stored_expired, "room{humidity}>50", &[1]).await;
    assert_selected(stored_expired, "room{temperature}>30", &[]).await;
    let received_expired = || {
        one_room(
            vec![part_of(warm("urn:r:1", "temperature", 35))],
            holding(vec![part_of(expired(warm("urn:r:1", "humidity", 60)))]),
        )
    };
    assert_selected(received_expired, "room{humidity}>50", &[]).await;
    assert_selected(received_expired, "room{temperature}>30", &[1, 2]).await;
}

/// Clause 4.5.5.3: an instance whose `expiresAt` has passed "shall be discarded,
/// thereafter the one with the most recent observedAt" is provided, so an
/// expired one displaces no older one that stands.
#[tokio::test]
async fn an_expired_instance_displaces_none_that_stands() {
    let older = || observed(property(35), "2021-01-01T00:00:00Z");
    let newer_expired = || until(observed(property(20), "2022-01-01T00:00:00Z"), "2023-01-01T00:00:00Z");
    for (here, there) in [(older(), newer_expired()), (newer_expired(), older())] {
        let tenant = || {
            one_room(
                vec![room("urn:r:1", &[("temperature", here.clone())])],
                holding(vec![room("urn:r:1", &[("temperature", there.clone())])]),
            )
        };
        assert_selected(tenant, "room{temperature}>30", &[1, 2]).await;
        assert_selected(tenant, "room{temperature}<30", &[]).await;
    }
}

/// Clause 4.3.6.2: what an auxiliary source holds is "only included if it is
/// supplementary": it adds the Attribute nobody else has, overrides none, and
/// supplies no Entity nobody else holds.
#[tokio::test]
async fn an_auxiliary_source_supplements_the_parts_of_the_others() {
    let supplemented = |stored: bool| {
        move || {
            let stored = stored.then(|| modified(room("urn:r:1", &[("temperature", property(35))]), 2024));
            one_room(
                stored.into_iter().collect(),
                Sources::from(vec![
                    Source::of_rooms(vec![modified(
                        room("urn:r:1", &[("temperature", property(20)), ("humidity", property(60))]),
                        2025,
                    )])
                    .auxiliary(),
                ]),
            )
        }
    };
    assert_selected(supplemented(true), "room{humidity}>50", &[1, 2]).await;
    assert_selected(supplemented(true), "room{temperature}>30", &[1, 2]).await;
    assert_selected(supplemented(false), "room{humidity}>50", &[]).await;
    let missing = supplemented(false)();
    selected_by_the_store(&missing, "room{humidity}>50").await.expect("the hops are followed");
    selected_in_memory(&missing, "room{humidity}>50").await.expect("the filter is decided");
    pretty_assertions::assert_eq!(
        missing.asked(),
        Vec::<Vec<String>>::new(),
        "a Room nobody holds is asked of no auxiliary source"
    );
}

/// A Room no source holds a part of is whole as it is stored, so the store runs
/// the filter as it was written.
#[tokio::test]
async fn an_entity_no_source_answered_a_part_of_is_left_to_the_store() {
    let tenant = one_room(vec![room("urn:r:1", &[("temperature", property(35))])], Sources::default());
    let written = Arc::new(compiled(&named("room{temperature}>30")));
    let hops = tenant
        .service
        .source_held_hops(&ContextTarget::Live, &written, SplitEntities::Split)
        .await
        .expect("the hops are followed");
    assert!(Arc::ptr_eq(&hops.applied_to(Arc::clone(&written)), &written));
    pretty_assertions::assert_eq!(tenant.asked(), vec![ids(&["urn:r:1"])]);
}

/// The targets of a level are asked for at once, however many entities name
/// them, whether a Room stored here or the part of one at a source does, and each
/// once in the whole filter. The store lists each chain once and reads the parts
/// it holds of a level at once.
#[tokio::test]
async fn each_target_is_asked_for_once_a_level_at_a_time() {
    let q = "room{floor{level}}>5;room{floor{level}}<50;room{humidity}>0";
    let tenant = rooms_in_parts();
    selected_by_the_store(&tenant, q).await.expect("the hops are followed");
    let rooms = ids(&["urn:r:1", "urn:r:2", "urn:r:3", "urn:r:4", "urn:r:5"]);
    pretty_assertions::assert_eq!(tenant.asked(), vec![rooms.clone(), ids(&["urn:f:2", "urn:f:1"])]);
    pretty_assertions::assert_eq!(
        tenant.batches(),
        vec![ids(&["urn:r:1", "urn:r:3", "urn:r:4", "urn:r:5"]), ids(&["urn:f:1", "urn:f:2"])]
    );
    pretty_assertions::assert_eq!(tenant.listed().len(), 4, "three pages of Rooms and one of Floors");

    let tenant = rooms_in_parts();
    selected_in_memory(&tenant, q).await.expect("the filter is decided");
    let asked: Vec<Vec<String>> = tenant
        .asked()
        .into_iter()
        .map(|mut asked| {
            asked.sort_unstable();
            asked
        })
        .collect();
    pretty_assertions::assert_eq!(asked, vec![rooms, ids(&["urn:f:1", "urn:f:2"])]);
    pretty_assertions::assert_eq!(tenant.batches().len(), 2, "one read of the store for each level");
}

/// Clause 5.12: a registration is matched by type, so a Room is asked for by the
/// types stored of it and those declared of it, each once, that a source is
/// registered for.
#[tokio::test]
async fn a_stored_target_is_asked_for_by_its_stored_and_its_declared_types() {
    let tenant = || {
        let mut tenant = Store {
            entities: vec![
                sensor("urn:s:1", "urn:r:1", Some("https://example.com/Hall")),
                sensor("urn:s:2", "urn:r:1", ROOM),
                sensor("urn:s:3", "urn:r:1", Some("https://example.com/Cellar")),
            ],
            ..Store::default()
        };
        tenant.entities.push(room("urn:r:1", &[("temperature", property(35))]));
        Tenant::of(tenant, registered_for(&["Room", "Hall"], Vec::new()))
    };
    for decided_by_the_store in [true, false] {
        let tenant = tenant();
        if decided_by_the_store {
            selected_by_the_store(&tenant, "room{temperature}>30").await.expect("the hops are followed");
        } else {
            selected_in_memory(&tenant, "room{temperature}>30").await.expect("the filter is decided");
        }
        let mut types = tenant.asked_as().concat();
        types.dedup();
        pretty_assertions::assert_eq!(types, ["https://example.com/Room", "https://example.com/Hall"]);
    }
}

/// Clause 4.12: the Rooms stored here count towards what one request gathers once
/// a source is registered for them, and those of a type none is registered for
/// count towards nothing.
#[tokio::test]
async fn the_stored_targets_a_source_is_registered_for_are_bounded() {
    let rooms = |entity_type: &'static str| {
        move || {
            let entities = (1..=4).flat_map(|n| {
                let id = format!("urn:r:{n}");
                [
                    sensor(&format!("urn:s:{n}"), &id, None),
                    part(&id, entity_type, &[("temperature", property(35))]),
                ]
            });
            Tenant::of(
                Store {
                    entities: entities.collect(),
                    ..Store::default()
                },
                Sources::default(),
            )
        }
    };
    assert_selected(rooms("Hall"), "room{temperature}>30", &[1, 2, 3, 4]).await;
    for refused in [
        selected_by_the_store(&rooms("Room")(), "room{temperature}>30").await,
        selected_in_memory(&rooms("Room")(), "room{temperature}>30").await,
    ] {
        let refused = refused.expect_err("four Rooms pass a limit of three");
        assert!(matches!(refused, EntityError::LinkedTargets(_)), "{refused:?}");
    }
}

/// A tenant may store any number of Rooms beside the ones a source is registered
/// for by their identifiers. Those are asked for and counted towards nothing, and
/// the pages after the one that shows them list the registered ones alone.
#[tokio::test]
async fn the_stored_targets_no_registration_identifies_are_listed_once() {
    let tenant = || {
        let numbered = (1..=9)
            .map(|n| (n, format!("urn:a:{n}")))
            .chain([(10, "urn:r:1".to_owned()), (11, "urn:r:2".to_owned())]);
        let entities = numbered.flat_map(|(n, id)| [sensor(&format!("urn:s:{n}"), &id, None), room(&id, &[("temperature", property(35))])]);
        Tenant::of(
            Store {
                entities: entities.collect(),
                ..Store::default()
            },
            holding(vec![room("urn:r:2", &[("humidity", property(60))])]),
        )
    };
    assert_selected(tenant, "room{temperature}>30", &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]).await;
    assert_selected(tenant, "room{humidity}>50", &[11]).await;
    let tenant = tenant();
    selected_by_the_store(&tenant, "room{humidity}>50").await.expect("the hops are followed");
    pretty_assertions::assert_eq!(tenant.asked(), vec![ids(&["urn:r:1", "urn:r:2"])]);
    pretty_assertions::assert_eq!(tenant.listed().len(), 2, "the first page and the one of the registered Rooms");
}

/// A source that does not answer is reported, and its part is missing from the
/// Room, which is judged by the others.
#[tokio::test]
async fn a_source_that_does_not_answer_leaves_its_part_out() {
    let tenant = || {
        one_room(
            vec![room("urn:r:1", &[("temperature", property(35))])],
            Sources::from(vec![Source {
                silent: vec![1],
                ..Source::of_rooms(vec![room("urn:r:1", &[("humidity", property(60))])])
            }]),
        )
    };
    assert_selected(tenant, "room{temperature}>30", &[1, 2]).await;
    let hops = tenant()
        .service
        .source_held_hops(&ContextTarget::Live, &compiled(&named("room{temperature}>30")), SplitEntities::Split)
        .await
        .expect("the hops are followed");
    let room: Identifier = "urn:r:1".parse().expect("an identifier");
    pretty_assertions::assert_eq!(hops.failures(), [LinkedResolutionFailure::unreachable(&room, &"no response")]);
}

/// The type guard of a hop reads the types of the whole Entity (clause 4.16),
/// which a source's part may name one more of.
#[tokio::test]
async fn the_guard_of_a_hop_reads_the_types_of_every_part() {
    let tenant = || {
        let mut hall = part("urn:r:1", "Hall", &[("humidity", property(60))]);
        hall.types_mut().extend(["https://example.com/Room".parse().expect("a type")]);
        one_room(vec![room("urn:r:1", &[("temperature", property(35))])], holding(vec![hall]))
    };
    assert_selected(tenant, "room{\"https://example.com/Hall\":temperature}>30", &[1, 2]).await;
    assert_selected(tenant, "room{\"https://example.com/Cellar\":temperature}>30", &[]).await;
}

/// Without split Entities a Room stored here is whole: nothing is asked for it
/// and no part of it is read. A Room only a source holds is listed in one
/// statement and asked for in one request.
#[tokio::test]
async fn whole_entities_stored_here_are_asked_of_nobody() {
    let tenant = rooms_in_parts();
    let q = compiled(&named("room{humidity}>50"));
    tenant
        .service
        .source_held_hops(&ContextTarget::Live, &q, SplitEntities::Complete)
        .await
        .expect("the hops are followed");
    pretty_assertions::assert_eq!((tenant.listed().len(), tenant.batches().len()), (1, 0));
    pretty_assertions::assert_eq!(tenant.asked(), vec![ids(&["urn:r:2"])]);

    let tenant = rooms_in_parts();
    let sensors: Vec<&EntityState> = tenant.store.entities.iter().collect();
    let filter = expanded(&named("room{humidity}>50"));
    let gathered = tenant
        .service
        .distributed_linked_states(&ContextTarget::Live, &sensors, chains_of(&filter), Utc::now())
        .await
        .expect("the hops are followed");
    let first = gathered
        .linked
        .reached(&"urn:r:1".parse().expect("an identifier"), TargetDeclaration::Internal)
        .expect("Room 1 is stored");
    assert!(
        first.attributes().get("https://example.com/humidity").is_none(),
        "Room 1 is read as it is stored"
    );
    pretty_assertions::assert_eq!(tenant.asked(), vec![ids(&["urn:r:2"])]);
    pretty_assertions::assert_eq!(tenant.batches().len(), 1);
}

/// A registration is matched by type (clause 5.12), so the types two
/// Relationships declare an Entity of lead to parts of the one Entity, and
/// neither hop judges it by less. Where one type alone is declared of it, the
/// source of the other isn't registered for it.
#[tokio::test]
async fn two_relationships_of_one_level_judge_an_entity_by_the_parts_both_types_lead_to() {
    for (q, sensors) in [
        ("room{humidity}>50|floor{humidity}>50", &[1, 2][..]),
        ("floor{humidity}>50|room{humidity}>50", &[1, 2]),
        ("room{temperature}<30|floor{temperature}<30", &[1, 2]),
        ("room{humidity}>50", &[]),
        ("room{temperature}>30", &[1, 3]),
    ] {
        assert_selected(rooms_held_as_halls, q, sensors).await;
    }
}

/// Clause 4.5.5.3: the newer instance is at the source that only one of the
/// Relationships leads to, and makes the test false that holds for the part
/// stored here.
#[tokio::test]
async fn a_newer_instance_one_relationship_leads_to_decides_for_the_other() {
    for (q, sensors) in [
        ("room{temperature}>30;room{temperature}<100|floor{temperature}>30", &[3][..]),
        ("room{temperature}>30|far{floor{temperature}}>30", &[1, 3, 4]),
    ] {
        assert_selected(rooms_held_as_halls, q, sensors).await;
    }
}

/// Clause 4.5.23.1: a Relationship without an `objectType` reaches an Entity
/// stored here, as assembled as it is, and none that only a source holds.
#[tokio::test]
async fn a_relationship_without_an_object_type_reads_what_a_declared_one_leads_to() {
    assert_selected(rooms_held_as_halls, "bare{humidity}>50|floor{humidity}>50", &[2, 5]).await;
    let at_a_source_alone = || {
        Tenant::of(
            Store {
                entities: vec![
                    sensing("urn:s:1", &[("bare", undeclared("urn:r:1"))]),
                    sensing("urn:s:2", &[("floor", link("urn:r:1", "Hall"))]),
                ],
                ..Store::default()
            },
            registered_for(&["Hall"], vec![part("urn:r:1", "Hall", &[("humidity", property(60))])]),
        )
    };
    assert_selected(at_a_source_alone, "bare{humidity}>50|floor{humidity}>50", &[2]).await;
}

/// Room 3 is declared a Hall one hop later than `room{wing{…}}` passes it, and
/// only a Hall has the wing: the hop is followed again from the whole Room. It's
/// asked for once, by the type that leads to a source, and so is the Wing.
#[tokio::test]
async fn a_type_declared_at_a_later_hop_is_followed_from_every_hop_before() {
    let q = "room{wing{level}}>5|far{floor{humidity}}>50";
    assert_selected(rooms_held_as_halls, q, &[3, 4]).await;
    assert_selected(rooms_held_as_halls, "room{wing{level}}>5", &[]).await;
    let asked = [ids(&["urn:r:3"]), ids(&["urn:f:3"])];
    let tenant = rooms_held_as_halls();
    selected_by_the_store(&tenant, q).await.expect("the hops are followed");
    pretty_assertions::assert_eq!(tenant.asked(), asked);
    let tenant = rooms_held_as_halls();
    selected_in_memory(&tenant, q).await.expect("the filter is decided");
    pretty_assertions::assert_eq!(tenant.asked(), asked);
}

/// A chain may come back to the Room it started from and declare it of a further
/// type there: the Room is one Entity at both ends, and each is followed from the
/// whole of it.
#[tokio::test]
async fn a_type_a_cycle_declares_is_followed_from_where_it_began() {
    let tenant = || {
        Tenant::of(
            Store {
                entities: vec![
                    room("urn:r:1", &[("floor", floor("urn:f:1"))]),
                    part("urn:f:1", "Floor", &[("room", link("urn:r:1", "Hall"))]),
                    sensing("urn:s:1", &[("room", link("urn:r:1", "Room"))]),
                ],
                ..Store::default()
            },
            registered_for(
                &["Hall", "Wing"],
                vec![
                    part("urn:r:1", "Hall", &[("humidity", property(60)), ("wing", link("urn:f:9", "Wing"))]),
                    part("urn:f:9", "Wing", &[("level", property(9))]),
                ],
            ),
        )
    };
    for (q, sensors) in [
        ("room{humidity}>50", &[][..]),
        ("room{floor{room{humidity}}}>50", &[1]),
        ("room{floor{room{humidity}}}<50|room{humidity}>50", &[1]),
        ("room{floor{room{humidity}}}>50;room{wing{level}}>5", &[1]),
        ("room{floor{room{wing{level}}}}>5", &[1]),
    ] {
        assert_selected(tenant, q, sensors).await;
    }
}

/// An Entity is asked for again once it gains a type a source is registered for
/// it by, by all of these types, and never for one none is. It counts once
/// towards what one request gathers (clause 4.12).
#[tokio::test]
async fn an_entity_is_asked_for_again_only_by_a_further_type_a_source_is_registered_for() {
    let tenant = |later: &'static str| {
        let station = part("urn:x:4", "Station", &[("floor", link("urn:r:1", later))]);
        Tenant::of(
            Store {
                entities: vec![
                    station,
                    sensing("urn:s:1", &[("room", link("urn:r:1", "Room")), ("far", link("urn:x:4", "Station"))]),
                ],
                ..Store::default()
            },
            Sources {
                limit: NonZeroU32::MIN,
                ..Sources::from(vec![
                    Source::of_rooms(vec![room("urn:r:1", &[("temperature", property(20))])]),
                    Source::of("Hall", vec![part("urn:r:1", "Hall", &[("humidity", property(60))])]),
                ])
            },
        )
    };
    let q = "room{temperature}<30;room{humidity}>50|far{floor{level}}>5";
    let (room_alone, both) = (
        ids(&["https://example.com/Room"]),
        ids(&["https://example.com/Room", "https://example.com/Hall"]),
    );
    for (later, sensors, asked_as) in [
        ("Hall", &[1][..], vec![room_alone.clone(), both]),
        ("Cellar", &[], vec![room_alone.clone()]),
        ("Room", &[], vec![room_alone]),
    ] {
        let by_the_store = tenant(later);
        let in_memory = tenant(later);
        pretty_assertions::assert_eq!(selected_by_the_store(&by_the_store, q).await.expect("followed"), sensors, "{later}");
        pretty_assertions::assert_eq!(selected_in_memory(&in_memory, q).await.expect("decided"), sensors, "{later}");
        pretty_assertions::assert_eq!(by_the_store.asked_as(), asked_as, "{later}");
        pretty_assertions::assert_eq!(in_memory.asked_as(), asked_as, "{later}");
    }
}

/// Clause 4.3.6.2: an auxiliary source adds to an Entity that exists. One
/// registered for the type of one Relationship alone adds to what a source holds
/// by the type of another, whichever is met first.
#[tokio::test]
async fn an_auxiliary_source_adds_by_a_type_of_its_own_to_what_another_holds() {
    let tenant = |first: &'static str, later: &'static str| {
        move || {
            Tenant::of(
                Store {
                    entities: vec![
                        part("urn:x:4", "Station", &[("floor", link("urn:r:1", later))]),
                        sensing("urn:s:1", &[("room", link("urn:r:1", first))]),
                        sensing("urn:s:2", &[("far", link("urn:x:4", "Station"))]),
                    ],
                    ..Store::default()
                },
                Sources::from(vec![
                    Source::of_rooms(vec![room("urn:r:1", &[("temperature", property(20))])]),
                    Source::of("Hall", vec![part("urn:r:1", "Hall", &[("humidity", property(60))])]).auxiliary(),
                ]),
            )
        }
    };
    for (first, later) in [("Hall", "Room"), ("Room", "Hall")] {
        let q = "room{humidity}>50|far{floor{humidity}}>50";
        assert_selected(tenant(first, later), q, &[1, 2]).await;
        assert_selected(tenant(first, later), "room{temperature}<30|far{floor{temperature}}<30", &[1, 2]).await;
    }
    assert_selected(tenant("Hall", "Hall"), "room{humidity}>50|far{floor{humidity}}>50", &[]).await;
}

/// A listing leaves out the types no source is registered for after the page
/// that shows them. A Room left out so is still the Entity another Relationship
/// declares a Hall, whether it's stored here or at the source alone. The Hall the
/// last page shows tells of a registration whose pattern names those Rooms too,
/// which the page was listed without.
#[tokio::test]
async fn a_target_a_listing_left_out_is_judged_by_the_parts_a_further_type_leads_to() {
    let tenant = || {
        let many = (1..=5).map(|n| (n, format!("urn:a:{n}")));
        let rooms = many.chain([(6, "urn:r:6".to_owned())]);
        let mut entities: Vec<EntityState> = rooms
            .flat_map(|(n, id)| {
                [
                    sensing(&format!("urn:s:{n}"), &[("room", link(&id, "Room"))]),
                    room(&id, &[("temperature", property(35))]),
                ]
            })
            .collect();
        entities.extend([
            sensing("urn:s:7", &[("room", link("urn:r:7", "Room"))]),
            sensing("urn:s:8", &[("floor", link("urn:r:6", "Hall"))]),
            sensing("urn:s:9", &[("floor", link("urn:r:7", "Hall"))]),
            sensing("urn:s:10", &[("room", link("urn:r:9", "Hall"))]),
        ]);
        let hall = |id: &str| part(id, "Hall", &[("humidity", property(60))]);
        Tenant::of(
            Store { entities, ..Store::default() },
            registered_for(&["Hall"], vec![hall("urn:r:6"), hall("urn:r:7"), hall("urn:r:9")]),
        )
    };
    assert_selected(tenant, "room{humidity}>50|floor{humidity}>50", &[6, 7, 8, 9, 10]).await;
    assert_selected(tenant, "room{temperature}>30|floor{humidity}<50", &[1, 2, 3, 4, 5, 6]).await;
    let (one, both) = (tenant(), tenant());
    selected_by_the_store(&one, "room{humidity}>50").await.expect("the hops are followed");
    pretty_assertions::assert_eq!(one.listed().len(), 2, "the page that shows the Rooms and the one without them");
    selected_by_the_store(&both, "room{humidity}>50|floor{humidity}>50")
        .await
        .expect("the hops are followed");
    pretty_assertions::assert_eq!(both.listed().len(), 4, "a page of the Halls, and one of the Rooms among them");
    pretty_assertions::assert_eq!(both.asked(), vec![ids(&["urn:r:6", "urn:r:7", "urn:r:9"])]);
}

/// Two Sensors in Rooms 1 and 2, the first declared a Room and the second a Hall,
/// and one source with a block for the `temperature` of Rooms and one for the
/// `humidity` of Halls, which holds Room 1 as both.
fn one_registration_of_two_blocks(sensors: &[u8]) -> Tenant {
    let all = [
        sensing("urn:s:1", &[("room", link("urn:r:1", "Room"))]),
        sensing("urn:s:2", &[("room", link("urn:r:2", "Hall"))]),
    ];
    let mut first = room("urn:r:1", &[("temperature", property(20)), ("humidity", property(60))]);
    first.types_mut().extend(["https://example.com/Hall".parse().expect("a type")]);
    Tenant::of(
        Store {
            entities: all
                .into_iter()
                .filter(|sensor| numbers([sensor.id().as_str()].into_iter()).iter().all(|n| sensors.contains(n)))
                .collect(),
            ..Store::default()
        },
        Sources::from(vec![Source {
            blocks: vec![block_of_attributes("Room", &["temperature"]), block_of_attributes("Hall", &["humidity"])],
            ..Source::of_rooms(vec![first, part("urn:r:2", "Hall", &[("humidity", property(10))])])
        }]),
    )
}

/// Clauses 4.3.6.1 and 5.12: the source is registered for the `humidity` of Halls,
/// and nobody declares Room 1 one. A request names the types of all its targets, so
/// the source answers it for Room 1 too once a Hall is asked for beside it, which is
/// no part of Room 1 all the same.
#[tokio::test]
async fn an_entity_gets_no_part_from_a_block_only_the_type_of_another_leads_to() {
    for sensors in [&[1][..], &[1, 2]] {
        assert_selected(|| one_registration_of_two_blocks(sensors), "room{humidity}>50", &[]).await;
        assert_selected(|| one_registration_of_two_blocks(sensors), "room{temperature}<30", &[1]).await;
    }
    let tenant = one_registration_of_two_blocks(&[1, 2]);
    selected_by_the_store(&tenant, "room{humidity}>50").await.expect("the hops are followed");
    pretty_assertions::assert_eq!(tenant.sent().len(), 2, "one request for each block");
}

/// Room 1, declared a Room by Sensor 1 and a Hall by Station 4, which Sensor 2
/// names. The source of the Rooms holds its `temperature` and the one of the Halls
/// its `humidity`, each leaving the calls unanswered that `silent` names for it.
fn a_room_and_later_a_hall(silent: [&[usize]; 2]) -> Tenant {
    let [rooms, halls] = silent.map(<[usize]>::to_vec);
    Tenant::of(
        Store {
            entities: vec![
                part("urn:x:4", "Station", &[("floor", link("urn:r:1", "Hall"))]),
                sensing("urn:s:1", &[("room", link("urn:r:1", "Room"))]),
                sensing("urn:s:2", &[("far", link("urn:x:4", "Station"))]),
            ],
            ..Store::default()
        },
        Sources::from(vec![
            Source {
                silent: rooms,
                ..Source::of_rooms(vec![room("urn:r:1", &[("temperature", property(20))])])
            },
            Source {
                silent: halls,
                ..Source::of("Hall", vec![part("urn:r:1", "Hall", &[("humidity", property(60))])])
            },
        ]),
    )
}

/// The request a source is sent for Room 1 by the types `kinds` names.
fn sent_for_room_1(source: usize, kinds: &[&str]) -> SentRequest {
    SentRequest {
        source,
        ids: ids(&["urn:r:1"]),
        types: kinds.iter().map(|kind| format!("https://example.com/{kind}")).collect(),
    }
}

/// Room 1 is assembled anew once it is declared a Hall, from what each source
/// answered: the source of the Rooms, which answered before, is not asked again, so
/// it can no more take its part back than fail to give it. One that fails is
/// reported and leaves out its own part alone.
#[tokio::test]
async fn a_part_answered_before_stands_when_an_entity_gains_a_type() {
    let q = "room{temperature}<30;room{humidity}>50|far{floor{temperature}}<30;far{floor{humidity}}>50";
    let warm = "room{temperature}<30|far{floor{temperature}}<30|far{floor{humidity}}>90";
    let humid = "room{humidity}>50|far{floor{humidity}}>50|room{temperature}>90";
    for (silent, both, warm_ones, humid_ones, failures) in [
        ([&[][..], &[][..]], &[1, 2][..], &[1, 2][..], &[1, 2][..], 0),
        ([&[2], &[]], &[1, 2], &[1, 2], &[1, 2], 0),
        ([&[], &[2]], &[], &[1, 2], &[], 1),
        ([&[1], &[]], &[], &[], &[1, 2], 1),
    ] {
        let tenant = || a_room_and_later_a_hall(silent);
        assert_selected(tenant, q, both).await;
        assert_selected(tenant, warm, warm_ones).await;
        assert_selected(tenant, humid, humid_ones).await;
        for by_the_store in [true, false] {
            let tenant = tenant();
            if by_the_store {
                selected_by_the_store(&tenant, q).await.expect("the hops are followed");
            } else {
                selected_in_memory(&tenant, q).await.expect("the filter is decided");
            }
            pretty_assertions::assert_eq!(tenant.sent(), [sent_for_room_1(0, &["Room"]), sent_for_room_1(1, &["Hall"])], "{silent:?}");
        }
        let hops = tenant()
            .service
            .source_held_hops(&ContextTarget::Live, &compiled(&named(q)), SplitEntities::Split)
            .await
            .expect("the hops are followed");
        pretty_assertions::assert_eq!(hops.failures().len(), failures, "{silent:?}");
    }
}

/// Clause 4.3.6.2: an auxiliary source is asked for an Entity that exists. Room 1
/// is found out to only once the type a later Relationship declares leads to a
/// source that holds it, and the auxiliary source of the first type, passed over
/// until then, adds its part.
#[tokio::test]
async fn an_auxiliary_source_passed_over_adds_to_an_entity_found_to_exist_later() {
    let tenant = || {
        Tenant::of(
            Store {
                entities: vec![
                    part("urn:x:4", "Station", &[("floor", link("urn:r:1", "Hall"))]),
                    sensing("urn:s:1", &[("room", link("urn:r:1", "Room"))]),
                    sensing("urn:s:2", &[("far", link("urn:x:4", "Station"))]),
                ],
                ..Store::default()
            },
            Sources::from(vec![
                Source::of_rooms(Vec::new()),
                Source::of_rooms(vec![room("urn:r:1", &[("humidity", property(60))])]).auxiliary(),
                Source::of("Hall", vec![part("urn:r:1", "Hall", &[("temperature", property(20))])]),
            ]),
        )
    };
    assert_selected(tenant, "room{humidity}>50|far{floor{humidity}}>50", &[1, 2]).await;
    assert_selected(tenant, "room{humidity}>50", &[]).await;
    let tenant = tenant();
    selected_by_the_store(&tenant, "room{humidity}>50|far{floor{humidity}}>50")
        .await
        .expect("the hops are followed");
    pretty_assertions::assert_eq!(
        tenant.sent(),
        [sent_for_room_1(0, &["Room"]), sent_for_room_1(2, &["Hall"]), sent_for_room_1(1, &["Room"])]
    );
}

/// The target `id` of `types`, asked for by all of them but for the first
/// `asked_by`.
fn asked_for(id: &str, types: &[&str], asked_by: usize) -> SplitTarget {
    let types: Vec<EntityTypeName> = types
        .iter()
        .map(|name| format!("https://example.com/{name}").parse().expect("a type"))
        .collect();
    SplitTarget {
        id: id.parse().expect("an identifier"),
        gained: types.iter().skip(asked_by).cloned().collect(),
        types,
        holders: TargetHolders::Sources,
        answered: Vec::new(),
    }
}

/// The parts `source` holds of `targets`, each asked for by the types beside it, by
/// the identifier and the Attributes of each.
async fn parts_of(source: &Source, targets: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
    let targets: Vec<SplitTarget> = targets.iter().map(|(id, types)| asked_for(id, types, 0)).collect();
    let answered = Sources::from(vec![source.clone()]).fetch_parts(&targets).await.expect("the source answers");
    let mut parts: Vec<(String, Vec<String>)> = answered
        .answers
        .iter()
        .flat_map(|answer| &answer.entities)
        .map(|part| {
            let mut names: Vec<String> = part.state.attributes().names().map(ToString::to_string).collect();
            names.sort_unstable();
            (part.state.id().to_string(), names)
        })
        .collect();
    parts.sort_unstable();
    parts
}

/// Clauses 4.3.6.1 and 5.12: whatever is asked for beside it, a target gets what it
/// would get alone. A block covers its entities by their types and identifiers
/// together, and says which Attributes it has of them, while a request narrowed to
/// it names identifiers and types apart.
#[tokio::test]
async fn a_target_gets_beside_others_what_it_gets_alone() {
    let full = |name: &str| format!("https://example.com/{name}");
    let info = |entities: Option<Value>, attributes: &[&str]| {
        let mut document = json!({});
        if let Some(entities) = entities {
            document["entities"] = entities;
        }
        if !attributes.is_empty() {
            document["propertyNames"] = json!(attributes.iter().map(|name| full(name)).collect::<Vec<_>>());
        }
        sonic_rs::from_value(&document).expect("a registration block")
    };
    let of = |entity_type: &str| json!({"type": full(entity_type)});
    let climate = |id: &str, types: &[&str]| {
        let mut held = part(id, types[0], &[("temperature", property(20)), ("humidity", property(60))]);
        held.types_mut().extend(types.iter().map(|name| full(name).parse().expect("a type")));
        held
    };
    let targets: [(&str, &[&str]); 4] = [
        ("urn:r:1", &["Room"]),
        ("urn:r:2", &["Hall"]),
        ("urn:r:3", &["Room", "Cellar"]),
        ("urn:r:4", &["Hall", "Cellar"]),
    ];
    for (case, blocks) in [
        (
            "Attributes",
            vec![
                info(Some(json!([of("Room")])), &["temperature"]),
                info(Some(json!([of("Hall")])), &["humidity"]),
            ],
        ),
        (
            "an identifier",
            vec![info(Some(json!([{"type": full("Room"), "id": "urn:r:1"}, of("Hall")])), &[])],
        ),
        (
            "a pattern",
            vec![
                info(Some(json!([{"type": full("Cellar"), "idPattern": "[12]$"}, of("Hall")])), &["temperature"]),
                info(Some(json!([{"type": full("Room"), "idPattern": "[34]$"}])), &["humidity"]),
            ],
        ),
        ("no type", vec![info(None, &["temperature"]), info(Some(json!([of("Hall")])), &["humidity"])]),
        (
            "a type of another block",
            vec![
                info(Some(json!([of("Room"), of("Hall")])), &["temperature"]),
                info(Some(json!([of("Cellar")])), &["humidity"]),
            ],
        ),
    ] {
        for held in [&["Room", "Hall"][..], &["Hall", "Cellar"], &["Hall"], &["Cellar"]] {
            let source = Source {
                blocks: blocks.clone(),
                ..Source::of_rooms(targets.iter().map(|(id, _)| climate(id, held)).collect())
            };
            let mut alone = Vec::new();
            for target in targets {
                alone.extend(parts_of(&source, &[target]).await);
            }
            alone.sort_unstable();
            pretty_assertions::assert_eq!(parts_of(&source, &targets).await, alone, "registered by {case}, held as {held:?}");
        }
    }
}

/// Room 1, asked for as a Room before, is declared a Hall when Room 3 is met. The
/// source of the Rooms is asked for Room 3 alone. The one of the Halls, never asked
/// for either, is sent what any query of the two is narrowed to.
#[tokio::test]
async fn a_source_asked_for_an_entity_before_is_asked_for_the_others_beside_it() {
    let sources = Sources::from(vec![Source::of_rooms(Vec::new()), Source::of("Hall", Vec::new())]);
    let targets = [asked_for("urn:r:1", &["Room", "Hall"], 1), asked_for("urn:r:3", &["Room"], 0)];
    sources.fetch_parts(&targets).await.expect("the sources answer");
    let sent = sources.sent.lock().expect("the log is not poisoned").clone();
    let of = |source: usize, id: &str, kind: &str| SentRequest {
        source,
        ids: ids(&[id]),
        types: vec![format!("https://example.com/{kind}")],
    };
    let halls = SentRequest {
        ids: ids(&["urn:r:1", "urn:r:3"]),
        ..of(1, "urn:r:1", "Hall")
    };
    pretty_assertions::assert_eq!(sent, [of(0, "urn:r:3", "Room"), halls]);
}

/// Two blocks of one registration that cover the same identifiers, types and
/// Attributes are one request. They stay one where only the second registers Room 1,
/// asked for as a Room before, as the Hall it is declared now.
#[tokio::test]
async fn two_blocks_of_one_request_stay_one_where_an_entity_was_asked_for_by_one_of_them() {
    let room = json!({"type": "https://example.com/Room"});
    let hall = "https://example.com/Hall";
    let block = |entities: Value| sonic_rs::from_value(&json!({"entities": entities})).expect("a registration block");
    let blocks = vec![
        block(json!([room.clone(), {"type": hall, "id": "urn:r:9"}])),
        block(json!([room, {"type": hall}])),
    ];
    let source = Source {
        blocks,
        ..Source::of_rooms(vec![part("urn:r:1", "Hall", &[("humidity", property(60))])])
    };
    let sources = Sources::from(vec![source]);
    let targets = [asked_for("urn:r:1", &["Room", "Hall"], 1), asked_for("urn:r:3", &["Room"], 0)];
    let answered = sources.fetch_parts(&targets).await.expect("the source answers");
    pretty_assertions::assert_eq!(answered.answers.iter().map(|answer| answer.entities.len()).sum::<usize>(), 1);
    pretty_assertions::assert_eq!(sources.sent.lock().expect("the log is not poisoned").len(), 1);
}
