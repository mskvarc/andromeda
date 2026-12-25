//! A source that leaves a hop of q unanswered costs an `EntityMap` none of the Entities that name what it holds.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    header_matcher::present,
    namespace::Namespace,
    outcome::Done,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{EntityMapRequest, ResultsCount},
    },
    model::{Entity, EntityId, NgsiLdMediaType, Output, Relationship, VocabTerm},
    query::{EntitySplitting, Join, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};
use wiremock::{
    Mock,
    ResponseTemplate,
    matchers::{method, path},
};

/// The numbers of the Sensors, and the humidity of the Room each is in.
const HUMIDITIES: [(u8, i64); 4] = [(1, 60), (2, 40), (3, 60), (4, 60)];

/// Who holds the Sensors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sensors {
    /// The broker alone, whose store then decides the filter.
    Here,
    /// The broker, and the source a part of Sensor 1, so that the filter is decided on the merged Entities.
    InParts,
}

/// The path Room `n` is retrieved on.
fn room_path(namespace: &Namespace, n: u8) -> Result<String> {
    Ok(format!("/ngsi-ld/v1/entities/{}", namespace.urn("Room", n)?))
}

/// Has `source` answer the next retrieval of each Room with 500, and those after it as before.
async fn fail_once(source: &ContextSource, namespace: &Namespace) -> Result<()> {
    for (n, _) in HUMIDITIES {
        let failure = Mock::given(method("GET"))
            .and(path(room_path(namespace, n)?))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .with_priority(1);
        source.mount(failure).await?;
    }
    Ok(())
}

/// Creates the Sensors, each in the Room of its number, and registers `source` for the Rooms, which it holds, and for the
/// Sensors where it has a part of one. Neither registration sets a cooldown, so a source that failed is asked again. They
/// are deleted with what is returned.
async fn place(namespace: &Namespace, source: &ContextSource, sensors: Sensors) -> Result<Vec<Cleanup>> {
    let broker = broker::front()?;
    let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
    let registered = |number: u8, kind: &str, operation| -> Result<_> {
        Ok(CSourceRegistration::builder(source.root_endpoint()?)
            .id(namespace.registration_id(number)?)
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(namespace.entity_type(kind)?).with_id_pattern(namespace.id_pattern(kind)?)])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([operation])
            .build()?)
    };
    broker
        .registrations()
        .register(&registered(1, "Room", DistributedOperation::RetrieveEntity)?)
        .send()
        .await?;
    // The registrations are deleted when a round ends: a forward to one left behind fails at its endpoint.
    let mut registrations = vec![Cleanup::of(&broker).registration(&namespace.registration_id(1)?)];
    match sensors {
        Sensors::Here => {}
        Sensors::InParts => {
            let part = Entity::output_builder()
                .id(namespace.urn("Sensor", 1)?)
                .entity_type(sensor_type.clone())
                .property("battery", 80)
                .build()?;
            let queried = SourceRequest::new(Method::GET, "/ngsi-ld/v1/entities").query_containing("type", format!("Sensor_{namespace}"));
            source.answer_when(queried, source_answer::entities(&[part])).await?;
            broker
                .registrations()
                .register(&registered(2, "Sensor", DistributedOperation::QueryEntity)?)
                .send()
                .await?;
            registrations.push(Cleanup::of(&broker).registration(&namespace.registration_id(2)?));
        }
    }
    let mut here = Vec::new();
    for (n, humidity) in HUMIDITIES {
        let room_id = namespace.urn("Room", n)?;
        let room = Entity::output_builder()
            .id(room_id.clone())
            .entity_type(room_type.clone())
            .property("humidity", humidity)
            .build()?;
        source.answer(Method::GET, &room_path(namespace, n)?, source_answer::entity(&room)).await?;
        here.push(
            Entity::builder()
                .id(namespace.urn("Sensor", n)?)
                .entity_type(sensor_type.clone())
                .relationship("room", Relationship::builder(room_id).object_type(VocabTerm::from(&room_type)))
                .build()?,
        );
    }
    broker.entities().batch_create(&here).send().await?.done()?;
    Ok(registrations)
}

/// The identifiers of `entities`, in the order of the page.
fn ids(entities: &[Entity<Output>]) -> Vec<EntityId> {
    entities.iter().map(|entity| entity.id.clone()).collect()
}

/// Pins: over four Sensors stored here, each in a Room a Context Source holds, Query Entities with a q asking for a Room
/// with a humidity above 50 answers no Sensor and an `NGSILD-Warning` while the source answers 500, on the page that
/// creates the `EntityMap` and on a page under it. The pages of that map, read again from the first once the source
/// answers, answer and count each of the three matching Sensors once, and the map then lists these and not the fourth.
/// The same with `splitEntities` false and true, and with a part of a Sensor at the source
/// Clause: 4.3.6.7, 5.5.9.3, 5.5.14, 4.5.23.1, 5.7.2.4, 6.3.17
/// Recorded: clause 4.3.6.7 removes what does "not match the filters at the time of checking", and an Entity whose Room
/// nobody answered for was not checked
#[gtest]
#[tokio::test]
async fn n_fed_qry_9896_an_unanswered_hop_costs_the_map_no_entity() -> Result<()> {
    for (splitting, sensors) in [
        (EntitySplitting::Whole, Sensors::Here),
        (EntitySplitting::Split, Sensors::Here),
        (EntitySplitting::Split, Sensors::InParts),
    ] {
        let case = format!("{splitting:?}, {sensors:?}");
        let namespace = Namespace::fresh();
        let source = ContextSource::start().await?;
        let _registrations = place(&namespace, &source, sensors).await?;
        let sensor_type = namespace.entity_type("Sensor")?;
        let sensor = |n: u8| namespace.urn("Sensor", n);
        let reading = broker::front()?.with_accept(Accept::new(NgsiLdMediaType::Json));
        let entities = reading.entities();
        let query = || {
            entities
                .query()
                .entity_type(&sensor_type)
                .q(q::attr("room").linked("humidity").gt(50))
                .join(Join::Inline)
                .split_entities(splitting)
                .count(ResultsCount::Include)
                .limit(2)
        };

        fail_once(&source, &namespace).await?;
        let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
        expect_that!(created.items(), is_empty(), "{case}, creating the map");
        expect_that!(created.warnings(), present(), "{case}, creating the map");
        let map = created.entity_map().valid().or_fail()?;
        let reused = EntityMapRequest::reuse(map.clone());
        let page = query().entity_map(&reused).send().await?;
        expect_that!(ids(page.items()), container_eq([sensor(1)?, sensor(3)?]), "{case}");

        fail_once(&source, &namespace).await?;
        let page = query().offset(2).entity_map(&reused).send().await?;
        expect_that!(page.items(), is_empty(), "{case}, under the map");
        expect_that!(page.warnings(), present(), "{case}, under the map");
        for (offset, expected) in [(0, vec![sensor(1)?, sensor(3)?]), (2, vec![sensor(4)?])] {
            let page = query().offset(offset).entity_map(&reused).send().await?;
            expect_that!(ids(page.items()), container_eq(expected), "{case}, from {offset}");
            expect_that!(page.total(), some(eq(3)), "{case}, from {offset}");
        }

        let listed = reading.entity_maps().retrieve(&map.id().or_fail()?).send().await?;
        for (n, humidity) in HUMIDITIES {
            let is_listed = listed.entity_map.contains_key(&sensor(n)?);
            expect_that!(is_listed, eq(humidity > 50), "{case}, the entry of {n}");
        }
    }
    Ok(())
}
