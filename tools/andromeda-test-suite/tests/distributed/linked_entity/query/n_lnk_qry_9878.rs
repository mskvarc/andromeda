//! A hop of q judges a linked Entity by all its parts where every linking Entity is stored here.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{Entity, Input, NgsiLdMediaType, Relationship, VocabTerm},
    query::{
        EntitySplitting,
        Join,
        q::{self, builders::QueryBuilder},
    },
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// What each broker holds of the Rooms and Floors.
struct Parts {
    /// The front broker's Entities.
    here: Vec<Entity<Input>>,
    /// Broker B's.
    at_b: Vec<Entity<Input>>,
}

/// A filter over the Rooms of the Sensors, and the Sensors it selects.
struct RoomFilter {
    /// The filter, `None` for every Sensor.
    q: Option<QueryBuilder>,
    /// How deep its hops go.
    depth: u32,
    /// The numbers of the Sensors it selects of whole Entities.
    whole: &'static [u8],
    /// The numbers of those it selects of split ones.
    split: &'static [u8],
}

/// The Rooms and Floors of one namespace at the front broker and at broker B: Room 1 with a temperature here and a
/// humidity at B, Room 2 at B alone, Room 3 here alone with both, Room 4 with a temperature here and at B its floor, which
/// is at B too.
fn parts(namespace: &Namespace) -> Result<Parts> {
    let room = |n: u8| -> Result<_> { Ok(Entity::builder().id(namespace.urn("Room", n)?).entity_type(namespace.entity_type("Room")?)) };
    let floor_type = namespace.entity_type("Floor")?;
    let here = vec![
        room(1)?.property("temperature", 20).build()?,
        room(3)?.property("temperature", 20).property("humidity", 60).build()?,
        room(4)?.property("temperature", 20).build()?,
    ];
    let at_b = vec![
        room(1)?.property("humidity", 60).build()?,
        room(2)?.property("humidity", 60).build()?,
        room(4)?
            .relationship(
                "floor",
                Relationship::builder(namespace.urn("Floor", 1)?).object_type(VocabTerm::from(&floor_type)),
            )
            .build()?,
        Entity::builder()
            .id(namespace.urn("Floor", 1)?)
            .entity_type(floor_type)
            .property("level", 9)
            .build()?,
    ];
    Ok(Parts { here, at_b })
}

fn filters() -> [RoomFilter; 5] {
    let cool = || q::attr("room").linked("temperature").lt(30);
    let humid = || q::attr("room").linked("humidity").gt(50);
    let filter = |q, depth, whole, split| RoomFilter { q, depth, whole, split };
    [
        filter(None, 1, &[1, 2, 3, 4, 5, 6], &[1, 2, 3, 4, 5, 6]),
        filter(Some(humid()), 1, &[2, 3], &[1, 2, 3, 5]),
        filter(Some(cool()), 1, &[1, 3, 4, 5], &[1, 3, 4, 5]),
        filter(Some(cool().and(humid())), 1, &[3], &[1, 3, 5]),
        filter(Some(q::attr("room").linked("floor").linked("level").gt(5)), 2, &[], &[4]),
    ]
}

/// Pins: over Sensors stored here alone, in Rooms held here, at broker B or in a part at each, Query Entities with a q
/// asking for something of the Room, no Context Source answering a Sensor, selects the Sensors by every part of the Room
/// with `splitEntities` true and by the Room stored here with false, one hop further through a Relationship only the part
/// at B has, and through a Relationship without an `objectType` a Room stored here in part but none only B holds. It counts
/// the Sensors it selects and answers them two to a page
/// Clause: 4.3.6.7, 4.5.23.1, 5.7.2.4, 5.5.9, 6.3.13
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9878_a_linked_entity_in_parts_selects_the_entities_stored_here() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
    let registration_id = namespace.registration_id(1)?;
    let registered = |kind: &str| -> Result<EntityInfo> { Ok(EntityInfo::new(namespace.entity_type(kind)?).with_id_pattern(namespace.id_pattern(kind)?)) };
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([registered("Sensor")?, registered("Room")?, registered("Floor")?])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let Parts { mut here, at_b } = parts(&namespace)?;
    for (n, room, object_type) in [
        (1, 1, Some(&room_type)),
        (2, 2, Some(&room_type)),
        (3, 3, Some(&room_type)),
        (4, 4, Some(&room_type)),
        (5, 1, None),
        (6, 2, None),
    ] {
        let relationship = Relationship::builder(namespace.urn("Room", room)?).maybe_object_type(object_type.map(VocabTerm::from));
        here.push(
            Entity::builder()
                .id(namespace.urn("Sensor", n)?)
                .entity_type(sensor_type.clone())
                .relationship("room", relationship)
                .build()?,
        );
    }
    broker.entities().batch_create(&here).send().await?.done()?;
    broker_b.entities().batch_create(&at_b).send().await?.done()?;

    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let entities = reading.entities();
    for (index, RoomFilter { q, depth, whole, split }) in filters().into_iter().enumerate() {
        for (splitting, sensors) in [(EntitySplitting::Whole, whole), (EntitySplitting::Split, split)] {
            let expected = sensors.iter().map(|n| Ok(namespace.urn("Sensor", n)?)).collect::<Result<Vec<_>>>()?;
            let count = u32::try_from(expected.len())?;
            let query = || {
                entities
                    .query()
                    .entity_type(&sensor_type)
                    .maybe_q(q.clone())
                    .join(Join::Inline)
                    .join_level(depth)
                    .split_entities(splitting)
                    .count(ResultsCount::Include)
            };
            let page = query().send().await?;
            let answered: Vec<_> = page.items().iter().map(|sensor| sensor.id.clone()).collect();
            expect_that!(answered, container_eq(expected.clone()), "filter {index} {splitting:?}");
            expect_that!(page.total(), some(eq(u64::from(count))), "filter {index} {splitting:?}");
            let mut paged = Vec::new();
            for offset in (0..count).step_by(2) {
                let page = query().limit(2).offset(offset).send().await?;
                expect_that!(page.total(), some(eq(u64::from(count))), "filter {index} {splitting:?} from {offset}");
                paged.extend(page.items().iter().map(|sensor| sensor.id.clone()));
            }
            expect_that!(paged, container_eq(expected), "the pages of filter {index} {splitting:?}");
        }
    }
    Ok(())
}
