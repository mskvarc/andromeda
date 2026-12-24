//! The linked Entities stored here in part are asked of a Context Source a page at a time, and only of split Entities.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    forwarded_query::query_values,
    namespace::Namespace,
    outcome::Done,
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{Entity, NgsiLdMediaType, Relationship},
    query::{EntitySplitting, Join, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};
use std::collections::BTreeSet;

/// The Sensors the broker holds of each type.
const SENSORS: usize = 150;

/// The Entities asked for in one page.
const PAGE: u32 = 10;

/// Where the source is asked for its Entities.
const ENTITIES: &str = "/r/ngsi-ld/v1/entities";

/// Pins: over 150 Sensors, each in a Room of its own stored here with a temperature, and 150 Meters all in one such Room,
/// a Context Source being registered for the Rooms alone, Query Entities with a q asking for a Room with a humidity above
/// 30 and `splitEntities` true reaches the source with two requests naming each Room of the Sensors once, answers and
/// counts the one Sensor whose Room the source has a humidity of. For the Meters it reaches the source with one, answers a
/// page of 10 of them and counts them all. With `splitEntities` false it answers and counts none, and then, and without a
/// hop, it reaches the source with none
/// Clause: 4.3.6.7, 5.7.2.4, 5.5.9, 6.3.13
#[gtest]
#[tokio::test]
async fn n_fed_qry_9879_the_parts_of_linked_entities_are_asked_of_a_source_a_page_at_a_time() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let (sensor_type, meter_type, room_type) = (
        namespace.entity_type("Sensor")?,
        namespace.entity_type("Meter")?,
        namespace.entity_type("Room")?,
    );
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.endpoint("r")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);
    let mut entities = Vec::new();
    for n in 0..SENSORS {
        entities.push(
            Entity::builder()
                .id(namespace.urn("Room", n)?)
                .entity_type(room_type.clone())
                .property("temperature", 20)
                .build()?,
        );
        for (kind, entity_type, room) in [("Sensor", &sensor_type, n), ("Meter", &meter_type, 7)] {
            entities.push(
                Entity::builder()
                    .id(namespace.urn(kind, n)?)
                    .entity_type(entity_type.clone())
                    .relationship("room", Relationship::builder(namespace.urn("Room", room)?))
                    .build()?,
            );
        }
    }
    broker.entities().batch_create(&entities).send().await?.done()?;
    let humid = Entity::output_builder()
        .id(namespace.urn("Room", 7)?)
        .entity_type(room_type.clone())
        .property("humidity", 60)
        .build()?;
    source.answer(Method::GET, ENTITIES, source_answer::entities(&[humid])).await?;

    let reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let unfollowed = reader
        .entities()
        .query()
        .entity_type(&sensor_type)
        .q(q::attr("room"))
        .split_entities(EntitySplitting::Split)
        .send()
        .await?;
    expect_that!(unfollowed.items(), not(is_empty()));
    let mut asked_before = 0;
    let sensor = BTreeSet::from([namespace.urn_text("Sensor", 7)]);
    let meters: BTreeSet<String> = (0..SENSORS).map(|n| namespace.urn_text("Meter", n)).collect();
    for (entity_type, splitting, requests, rooms, selected) in [
        (&sensor_type, EntitySplitting::Whole, 0, 0, &BTreeSet::new()),
        (&sensor_type, EntitySplitting::Split, 2, SENSORS, &sensor),
        (&meter_type, EntitySplitting::Whole, 0, 0, &BTreeSet::new()),
        (&meter_type, EntitySplitting::Split, 1, 1, &meters),
    ] {
        let page = reader
            .entities()
            .query()
            .entity_type(entity_type)
            .q(q::attr("room").linked("humidity").gt(30))
            .join(Join::Inline)
            .split_entities(splitting)
            .limit(PAGE)
            .count(ResultsCount::Include)
            .send()
            .await?;
        expect_that!(page.total(), some(eq(u64::try_from(selected.len())?)), "{entity_type} {splitting:?}");
        let answered: Vec<String> = page.items().iter().map(|entity| entity.id.to_string()).collect();
        expect_that!(answered, len(eq(selected.len().min(usize::try_from(PAGE)?))), "{entity_type} {splitting:?}");
        expect_that!(answered.iter().collect::<BTreeSet<_>>(), len(eq(answered.len())), "{entity_type} {splitting:?}");
        expect_that!(answered, each(predicate(|id: &String| selected.contains(id))), "{entity_type} {splitting:?}");
        let received = source.received_on(Method::GET, ENTITIES).await?;
        let asked: Vec<String> = received.iter().skip(asked_before).flat_map(|request| query_values(request, "id")).collect();
        asked_before = received.len();
        expect_that!(asked, len(eq(requests)), "{entity_type} {splitting:?}");
        let named: Vec<&str> = asked.iter().flat_map(|ids| ids.split(',')).collect();
        expect_that!(named, len(eq(rooms)), "{entity_type} {splitting:?}");
        expect_that!(named.iter().collect::<BTreeSet<_>>(), len(eq(rooms)), "{entity_type} {splitting:?}");
    }
    Ok(())
}
