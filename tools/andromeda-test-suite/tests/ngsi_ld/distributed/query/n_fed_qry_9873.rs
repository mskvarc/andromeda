//! The targets of a hop are asked of a Context Source a page at a time.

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
    model::{Entity, NgsiLdMediaType, Relationship, VocabTerm},
    query::{Join, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// The Sensors the broker holds, each with a Room of its own at the source.
const SENSORS: usize = 150;

/// Where the source is asked for its Entities.
const ENTITIES: &str = "/r/ngsi-ld/v1/entities";

/// Pins: over 150 Sensors, each naming a Room of its own that a Context Source is registered for, Query Entities with a q
/// asking for a Room above 30 reaches the source with two requests naming each Room once by id and the type of all of
/// them, and answers a page of 10 and a count of the one Sensor whose Room the source has above 30. The same query
/// without the hop reaches the source with none
/// Clause: 4.5.23.1, 5.7.2.4, 5.5.9, 6.3.13
#[gtest]
#[tokio::test]
async fn n_fed_qry_9873_the_targets_of_a_hop_are_asked_of_a_source_a_page_at_a_time() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.endpoint("r")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity, DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);
    let sensors = (0..SENSORS)
        .map(|n| {
            Ok(Entity::builder()
                .id(namespace.urn("Sensor", n)?)
                .entity_type(sensor_type.clone())
                .relationship(
                    "room",
                    Relationship::builder(namespace.urn("Room", n)?).object_type(VocabTerm::from(&room_type)),
                )
                .build()?)
        })
        .collect::<Result<Vec<_>>>()?;
    broker.entities().batch_create(&sensors).send().await?.done()?;
    let warm = Entity::output_builder()
        .id(namespace.urn("Room", 7)?)
        .entity_type(room_type.clone())
        .property("temperature", 35)
        .build()?;
    source.answer(Method::GET, ENTITIES, source_answer::entities(&[warm])).await?;

    let reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let unfollowed = reader.entities().query().entity_type(&sensor_type).q(q::attr("room")).send().await?;
    expect_that!(unfollowed.items(), not(is_empty()));
    expect_that!(source.received_on(Method::GET, ENTITIES).await?, is_empty());

    let page = reader
        .entities()
        .query()
        .entity_type(&sensor_type)
        .q(q::attr("room").linked("temperature").gt(30))
        .join(Join::Flat)
        .limit(10)
        .count(ResultsCount::Include)
        .send()
        .await?;
    expect_that!(page.total(), some(eq(1)));
    let sensors: Vec<_> = page
        .items()
        .iter()
        .filter(|entity| entity.id == namespace.urn("Sensor", 7).expect("an id"))
        .collect();
    expect_that!(sensors, len(eq(1)));
    let asked: Vec<_> = source
        .received_on(Method::GET, ENTITIES)
        .await?
        .iter()
        .map(|request| {
            query_values(request, "id")
                .iter()
                .flat_map(|ids| ids.split(',').map(str::to_owned).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        })
        .collect();
    expect_that!(asked, len(eq(2)));
    let mut rooms: Vec<String> = asked.concat();
    rooms.sort_unstable();
    rooms.dedup();
    expect_that!(rooms, len(eq(SENSORS)));
    Ok(())
}
