//! A linked Entity is one Entity in a query, whichever types the Relationships leading to it declare.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{Entity, Input, NgsiLdMediaType, Property, Relationship, VocabTerm},
    query::{
        EntitySplitting,
        Join,
        q::{self, builders::QueryBuilder},
    },
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// When the temperature of a Room was observed here.
const EARLIER: &str = "2026-11-06T09:00:00Z";
/// When it was at broker B.
const LATER: &str = "2026-11-06T10:00:00Z";

/// Whether broker B answers a linking Entity too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sensors {
    /// The front broker holds every Sensor.
    Here,
    /// Broker B holds Sensor 9, in Room 1.
    AtBoth,
}

/// A filter over what the Sensors link to, and the Sensors it selects.
struct LinkFilter {
    /// The filter.
    q: QueryBuilder,
    /// The numbers of the Sensors it selects, Sensor 9 among them where Sensor 1 is.
    sensors: &'static [u8],
}

/// What each broker holds.
struct Parts {
    /// The front broker's Entities.
    here: Vec<Entity<Input>>,
    /// Broker B's.
    at_b: Vec<Entity<Input>>,
}

/// Rooms 1 and 3, Annex 6 and Station 4 at the front broker, and Rooms 1 and 3 and Annex 6 as Halls at broker B, which is
/// also where the Wing of Room 3 is. Sensor 1 names Room 1 as a Room, Sensor 2 as a Hall and Sensor 5 without a type.
/// Sensor 3 names Room 3 as a Room, and Station 4, which Sensor 4 names, names it as a Hall. Sensor 6 names Annex 6 as an
/// Annex.
fn parts(namespace: &Namespace, sensors: Sensors) -> Result<Parts> {
    let entity = |kind: &str, n: u8, entity_type: &str| -> Result<_> {
        Ok(Entity::builder().id(namespace.urn(kind, n)?).entity_type(namespace.entity_type(entity_type)?))
    };
    let link = |kind: &str, n: u8, object_type: Option<&str>| -> Result<_> {
        let object_type = object_type.map(|name| namespace.entity_type(name)).transpose()?;
        Ok(Relationship::builder(namespace.urn(kind, n)?).maybe_object_type(object_type.as_ref().map(VocabTerm::from)))
    };
    let temperature = |value: i64, observed_at: &str| -> Result<_> { Ok(Property::builder(value).observed_at(observed_at.parse()?)) };
    let sensor = |n: u8, name: &str, (kind, linked, object_type): (&str, u8, Option<&str>)| -> Result<Entity<Input>> {
        Ok(entity("Sensor", n, "Sensor")?.relationship(name, link(kind, linked, object_type)?).build()?)
    };
    let here = vec![
        entity("Room", 1, "Room")?.property("temperature", temperature(35, EARLIER)?).build()?,
        entity("Room", 3, "Room")?.property("temperature", temperature(35, EARLIER)?).build()?,
        entity("Room", 6, "Annex")?.property("temperature", temperature(10, EARLIER)?).build()?,
        entity("Station", 4, "Station")?.relationship("floor", link("Room", 3, Some("Hall"))?).build()?,
        sensor(1, "room", ("Room", 1, Some("Room")))?,
        sensor(2, "floor", ("Room", 1, Some("Hall")))?,
        sensor(3, "room", ("Room", 3, Some("Room")))?,
        sensor(4, "far", ("Station", 4, Some("Station")))?,
        sensor(5, "bare", ("Room", 1, None))?,
        sensor(6, "room", ("Room", 6, Some("Annex")))?,
    ];
    let mut at_b = vec![
        entity("Room", 1, "Hall")?
            .property("temperature", temperature(20, LATER)?)
            .property("humidity", 60)
            .build()?,
        entity("Room", 3, "Hall")?
            .property("humidity", 60)
            .relationship("wing", link("Wing", 3, Some("Wing"))?)
            .build()?,
        entity("Room", 6, "Hall")?.property("humidity", 60).build()?,
        entity("Wing", 3, "Wing")?.property("level", 9).build()?,
    ];
    match sensors {
        Sensors::Here => {}
        Sensors::AtBoth => at_b.push(sensor(9, "room", ("Room", 1, Some("Room")))?),
    }
    Ok(Parts { here, at_b })
}

fn filters() -> [LinkFilter; 7] {
    let of = |relationship: &str, attribute: &str| q::attr(relationship).linked(attribute);
    let humid = |relationship: &str| of(relationship, "humidity").gt(50);
    let filter = |q, sensors| LinkFilter { q, sensors };
    [
        filter(humid("room").or(humid("floor")), &[1, 2]),
        filter(
            of("room", "temperature")
                .gt(30)
                .and(of("room", "temperature").lt(100))
                .or(of("floor", "temperature").gt(30)),
            &[3],
        ),
        filter(
            of("room", "temperature")
                .lt(30)
                .and(of("room", "temperature").gt(15))
                .or(of("floor", "temperature").lt(30)),
            &[1, 2],
        ),
        filter(humid("bare").or(humid("floor")), &[2, 5]),
        filter(
            q::attr("room")
                .linked("wing")
                .linked("level")
                .gt(5)
                .or(q::attr("far").linked("floor").linked("humidity").gt(50)),
            &[3, 4],
        ),
        filter(humid("room"), &[]),
        filter(of("room", "temperature").gt(30), &[1, 3]),
    ]
}

/// Pins: over Room 1, stored here as a Room with a temperature of 35 and at broker B as a Hall with a newer one of 20 and a
/// humidity, B being registered for Halls, Wings and Annexes, a q of Query Entities with `splitEntities` true that crosses
/// a Relationship declaring the Room and one declaring the Hall judges both by the whole Entity, and so does a Relationship
/// without an `objectType` beside the second. A q crossing the first alone judges it by the Room stored here. Room 3 is
/// declared a Hall only by a Station one hop further, and is followed from there to the Wing that B holds of it all the
/// same. Annex 6, which nothing declares a Hall, gets no part from the Hall B holds under its identifier, although Room 1
/// is asked for as one beside it. Each answer counts the Sensors it selects, whether every Sensor is stored here or broker
/// B holds one
/// Clause: 4.3.6.7, 4.5.5.3, 4.5.23.1, 5.12, 5.7.2.4, 6.3.13
/// Recorded: a registration is matched by the types of the Entity asked for, and an Entity has the types it is stored with
/// and the ones the `objectType` of a Relationship leading to it declares
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9881_a_linked_entity_is_one_entity_under_every_type_declared_of_it() -> Result<()> {
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    for sensors in [Sensors::Here, Sensors::AtBoth] {
        let namespace = Namespace::fresh();
        let sensor_type = namespace.entity_type("Sensor")?;
        let registered: &[&str] = match sensors {
            Sensors::Here => &["Hall", "Wing", "Annex"],
            Sensors::AtBoth => &["Hall", "Wing", "Annex", "Sensor"],
        };
        let entities = registered
            .iter()
            .map(|name| Ok(EntityInfo::new(namespace.entity_type(name)?)))
            .collect::<Result<Vec<_>>>()?;
        let registration_id = namespace.registration_id(1)?;
        let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities(entities).build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::QueryEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
        let Parts { here, at_b } = parts(&namespace, sensors)?;
        broker.entities().batch_create(&here).send().await?.done()?;
        broker_b.entities().batch_create(&at_b).send().await?.done()?;
        for (index, LinkFilter { q, sensors: selected }) in filters().into_iter().enumerate() {
            let further: &[u8] = match sensors {
                Sensors::AtBoth if selected.contains(&1) => &[9],
                Sensors::AtBoth | Sensors::Here => &[],
            };
            let expected = selected
                .iter()
                .chain(further)
                .map(|n| Ok(namespace.urn("Sensor", n)?))
                .collect::<Result<Vec<_>>>()?;
            let page = broker
                .with_accept(Accept::new(NgsiLdMediaType::Json))
                .entities()
                .query()
                .entity_type(&sensor_type)
                .q(q)
                .join(Join::Inline)
                .join_level(2)
                .split_entities(EntitySplitting::Split)
                .count(ResultsCount::Include)
                .send()
                .await?;
            let answered: Vec<_> = page.items().iter().map(|sensor| sensor.id.clone()).collect();
            expect_that!(page.total(), some(eq(u64::try_from(expected.len())?)), "filter {index} {sensors:?}");
            expect_that!(answered, container_eq(expected), "filter {index} {sensors:?}");
        }
    }
    Ok(())
}
