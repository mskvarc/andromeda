//! A split query pages over the Rooms its attrs selects.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::room,
    shared_averages::{rooms_at, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::evolution::TemporalAttributeName,
    query::{EntitySplitting, temporal_query},
};

/// Pins: over three Rooms broker B alone holds, the second of them without a humidity, Query Temporal Evolution of Entities
/// with `splitEntities` true, attrs=humidity, limit 1 and count answers the first Room at offset 0 and the third at
/// offset 1, each counted 2, and no Room at offset 2
/// Clause: 5.7.4.3, 5.7.4.4, 5.5.9, 6.3.10, 6.3.13
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7503_a_split_query_pages_over_the_rooms_its_attrs_selects() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_type = namespace.entity_type("Room")?;
    let (first, third) = (namespace.urn("Room", 1)?, namespace.urn("Room", 3)?);
    for evolution in [
        room(&first, &room_type, 21, 40)?,
        temperature_at(&namespace.urn("Room", 2)?, &room_type, 0, 27)?,
        room(&third, &room_type, 23, 50)?,
    ] {
        broker_b.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for (offset, expected) in [(0, vec![first]), (1, vec![third]), (2, Vec::new())] {
        let page = broker
            .with_accept(Accept::any())
            .temporal()
            .query(temporal_query::after("2026-11-06T00:00:00Z".parse()?))
            .entity_type(&room_type)
            .attrs(vec!["humidity".parse::<TemporalAttributeName>()?])
            .split_entities(EntitySplitting::Split)
            .count(ResultsCount::Include)
            .limit(1)
            .offset(offset)
            .send()
            .await?;
        let answered: Vec<_> = page.items().iter().map(|room| room.id.clone()).collect();
        expect_that!(answered, eq(&expected), "at offset {offset}");
        expect_that!(page.total(), some(eq(2)), "at offset {offset}");
    }
    Ok(())
}
