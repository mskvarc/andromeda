//! A split temporal capture stores the instances its q keeps of a merged entity, as the live query answers them.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::{capture, values, values_of},
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    query::{EntitySplitting, q, temporal_query::TemporalQuery},
    snapshot::QueryDocument,
};

/// Pins: a Snapshot on broker A whose one temporal query has `splitEntities` true and q temperature>5, over an inclusive
/// registration of peer broker B, holds what the same query answers live: of Room 1, whose temperatures 1 and 9 broker A
/// holds and 8 and 2 broker B, the 9 and the 8 with the humidity broker B holds, of Room 2, which broker B holds alone,
/// the 7 and not the 3, of Room 3, which broker A holds alone, the 6 and not the 4, and no Room 4, whose temperatures are
/// 1 at one broker and 2 at the other
/// Clause: 5.16.1.4, 5.7.4.4, 4.9
/// Recorded: a Snapshot query is executed "following the behaviour described in clause 5.7.4.4", which includes "only the
/// Attribute instances [...] which meet the temporal, query and geoquery restrictions"
#[gtest]
#[tokio::test]
async fn n_snp_cre_9517_a_split_temporal_capture_stores_the_instances_its_q_keeps() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let temperature = |value, hour| Reading::new("temperature", value, hour);
    let mut kept = [Vec::new(), Vec::new()];
    for (number, here, there, temperatures, humidity) in [
        (
            1,
            vec![temperature(1, 8), temperature(9, 9)],
            vec![temperature(8, 10), temperature(2, 11), Reading::new("humidity", 40, 8)],
            vec![9, 8],
            vec![40],
        ),
        (2, vec![], vec![temperature(3, 8), temperature(7, 9)], vec![7], vec![]),
        (3, vec![temperature(6, 8), temperature(4, 9)], vec![], vec![6], vec![]),
        (4, vec![temperature(1, 8)], vec![temperature(2, 9)], vec![], vec![]),
    ] {
        let room = Room::of(&namespace, number)?;
        for (holder, readings) in [(&broker, here), (&broker_b, there)] {
            if !readings.is_empty() {
                room.hold(holder, &readings).await?;
            }
        }
        if !temperatures.is_empty() {
            kept[0].push((room.id.clone(), temperatures));
            kept[1].push((room.id, humidity));
        }
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let rooms = namespace.entity_type("Room")?;
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let snapshot_id = capture(
        &broker,
        &namespace,
        [QueryDocument::temporal_builder(window.clone())
            .entities([rooms.as_str()])
            .q(q::attr("temperature").gt(5).build()?)
            .split_entities(EntitySplitting::Split)
            .build()?],
    )
    .await?;
    let reader = broker.with_accept(Accept::any());
    let live = reader
        .temporal()
        .query(window.clone())
        .entity_type(&rooms)
        .q(q::attr("temperature").gt(5))
        .split_entities(EntitySplitting::Split)
        .send()
        .await?;
    for (attribute, kept) in ["temperature", "humidity"].into_iter().zip(&kept) {
        expect_that!(values_of(live.items(), attribute)?, eq(kept), "{attribute} live");
        expect_that!(
            values(reader.on_snapshot(&snapshot_id).temporal(), &rooms, attribute, window.clone()).await?,
            eq(kept),
            "{attribute} captured"
        );
    }
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
