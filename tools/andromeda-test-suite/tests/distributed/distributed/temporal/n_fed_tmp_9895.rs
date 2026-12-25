//! A temporal page that names one Entity of an `EntityMap` keeps the others a source holds.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    shared_averages::{rooms_at, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{EntityMapRequest, ResultsCount},
    },
    query::{EntitySplitting, temporal_query},
};

/// Pins: over the temperatures of Room 1 at the front broker and Rooms 2 and 3 at broker B, Query Temporal Evolution of
/// Entities naming an `EntityMap` of the three and the id of Room 2 answers that Room, and the same query naming the map
/// and no id then answers and counts all three, one to a page, with `splitEntities` false and true
/// Clause: 5.5.14, 4.3.6.7, 5.7.4.4, 6.3.13
#[gtest]
#[tokio::test]
async fn n_fed_tmp_9895_a_temporal_page_naming_one_entity_keeps_the_others_of_the_map() -> Result<()> {
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        let namespace = Namespace::fresh();
        let room_type = namespace.entity_type("Room")?;
        let rooms = [namespace.urn("Room", 1)?, namespace.urn("Room", 2)?, namespace.urn("Room", 3)?];
        for (room, holder) in rooms.iter().zip([&broker, &broker_b, &broker_b]) {
            let evolution = temperature_at(room, &room_type, 0, 21)?;
            holder.temporal().create_or_update(&evolution).send().await?.created()?;
        }
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // The registration is deleted when the round ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);

        let reading = broker.with_accept(Accept::any());
        let temporal = reading.temporal();
        let from = "2026-11-06T00:00:00Z".parse()?;
        let query = || {
            temporal
                .query(temporal_query::after(from))
                .entity_type(&room_type)
                .split_entities(splitting)
                .count(ResultsCount::Include)
        };
        let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
        expect_that!(created.total(), some(eq(3)), "{splitting:?}");
        let reused = EntityMapRequest::reuse(created.entity_map().valid().or_fail()?.clone());

        let page = query().ids(vec![rooms[1].clone()]).entity_map(&reused).send().await?;
        let answered: Vec<_> = page.items().iter().map(|room| &room.id).collect();
        expect_that!(answered, container_eq([&rooms[1]]), "{splitting:?}");
        for (offset, room) in (0..).zip(&rooms) {
            let page = query().limit(1).offset(offset).entity_map(&reused).send().await?;
            let answered: Vec<_> = page.items().iter().map(|room| &room.id).collect();
            expect_that!(answered, container_eq([room]), "{splitting:?}, at offset {offset}");
            expect_that!(page.total(), some(eq(3)), "{splitting:?}, at offset {offset}");
        }
    }
    Ok(())
}
