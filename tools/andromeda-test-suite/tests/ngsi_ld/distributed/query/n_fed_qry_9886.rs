//! What a join of split Entities asks of a Context Source follows the linked Entities.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    entity_matcher::{has_attribute, lacks_attribute},
    forwarded_query::query_values,
    linked_entity::linked_entities,
    namespace::Namespace,
    outcome::Done,
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityTypeName, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join, Locality, q, q::builders::QueryBuilder},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};
use std::collections::BTreeSet;

/// The Sensors and the Meters the broker holds.
const SENSORS: usize = 150;

/// Where the source is asked for its Entities.
const ENTITIES: &str = "/r/ngsi-ld/v1/entities";

/// A query joining the Rooms of the Entities of one type, and what it asks of the source.
struct JoinedQuery<'t> {
    /// The type.
    entity_type: &'t EntityTypeName,
    /// The filter.
    q: Option<QueryBuilder>,
    /// How the Entities are taken to be held.
    splitting: EntitySplitting,
    /// Whether the query stays at the broker.
    locality: Locality,
    /// The requests the source receives.
    requests: usize,
    /// The Rooms they name, each once.
    rooms: usize,
}

/// Pins: over 150 Sensors, each in a Room of its own stored here with a temperature, and 150 Meters all in one such Room,
/// a Context Source being registered for the Rooms alone, Query Entities of all Sensors with join inline and
/// `splitEntities` true reaches the source with two requests naming each Room once, and of all Meters with one naming the
/// one Room. With a q over the Room besides, the source gets no request beyond those. Every Entity in Room 7, the one the
/// source has a humidity of, shows it with both Attributes. With `splitEntities` false, and with `local` true, the source
/// gets none and Room 7 shows the temperature alone
/// Clause: 4.3.6.7, 4.5.23, 4.5.23.2, 5.2.23, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_fed_qry_9886_a_join_asks_a_source_for_each_split_linked_entity_once() -> Result<()> {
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
        .operations([DistributedOperation::RetrieveEntity, DistributedOperation::QueryEntity])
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
                    .relationship(
                        "room",
                        Relationship::builder(namespace.urn("Room", room)?).object_type(VocabTerm::from(&room_type)),
                    )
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
    let cool = || Some(q::attr("room").linked("temperature").lt(30));
    let split = |entity_type, q, requests, rooms| JoinedQuery {
        entity_type,
        q,
        splitting: EntitySplitting::Split,
        locality: Locality::Distributed,
        requests,
        rooms,
    };
    let queries = [
        split(&sensor_type, None, 2, SENSORS),
        split(&sensor_type, cool(), 2, SENSORS),
        split(&meter_type, None, 1, 1),
        split(&meter_type, cool(), 1, 1),
        JoinedQuery {
            splitting: EntitySplitting::Whole,
            ..split(&meter_type, cool(), 0, 0)
        },
        JoinedQuery {
            locality: Locality::Local,
            ..split(&meter_type, cool(), 0, 0)
        },
    ];
    let mut asked_before = 0;
    for (index, joined) in queries.into_iter().enumerate() {
        let page = reader
            .entities()
            .query()
            .entity_type(joined.entity_type)
            .maybe_q(joined.q)
            .join(Join::Inline)
            .split_entities(joined.splitting)
            .locality(joined.locality)
            .limit(u32::try_from(SENSORS)?)
            .send()
            .await?;
        expect_that!(page.items(), len(eq(SENSORS)), "query {index}");
        let rooms = || page.items().iter().flat_map(|entity| linked_entities(entity, &["room"]));
        expect_that!(rooms().count(), eq(SENSORS), "query {index}");
        let room_7 = Some(namespace.urn("Room", 7)?);
        let sevenths: Vec<_> = rooms().filter(|room| room.id == room_7).cloned().collect();
        expect_that!(sevenths, not(is_empty()), "query {index}");
        expect_that!(sevenths, each(has_attribute("temperature", any_attribute().value(20))), "query {index}");
        if joined.requests == 0 {
            expect_that!(sevenths, each(lacks_attribute("humidity")), "query {index}");
        } else {
            expect_that!(sevenths, each(has_attribute("humidity", any_attribute().value(60))), "query {index}");
        }
        let received = source.received().await?;
        let asked: Vec<String> = received.iter().skip(asked_before).flat_map(|request| query_values(request, "id")).collect();
        expect_that!(received.len() - asked_before, eq(joined.requests), "query {index}");
        asked_before = received.len();
        let named: Vec<&str> = asked.iter().flat_map(|ids| ids.split(',')).collect();
        expect_that!(named, len(eq(joined.rooms)), "query {index}");
        expect_that!(named.iter().collect::<BTreeSet<_>>(), len(eq(joined.rooms)), "query {index}");
    }
    Ok(())
}
