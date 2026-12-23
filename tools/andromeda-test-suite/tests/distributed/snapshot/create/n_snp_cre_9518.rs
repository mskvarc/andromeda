//! A split temporal capture counts lastN among the instances that meet its q, whichever broker holds them.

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
use std::num::NonZeroU64;

/// Pins: a Snapshot on broker A whose one temporal query has `splitEntities` true, q temperature>5 and `lastN` 1, over an
/// inclusive registration of peer broker B, holds what the same query answers live: the 8 of Room 1, whose temperatures 1
/// and 9 broker A holds and 8 and a later 2 broker B, the 7 of Room 2, whose 9, 7 and 3 broker B holds, and the 6 of Room
/// 3, whose 8, 6 and 4 broker A holds. With `lastN` 2 it holds the 9 and the 8, the 9 and the 7, and the 8 and the 6
/// Clause: 5.16.1.4, 5.7.4.4, 5.2.21, 4.9
/// Recorded: clause 5.7.4.4 includes "only the Attribute instances (up to lastN) [...] which meet the temporal, query and
/// geoquery restrictions", so the latest instance of a holder counts for nothing where the filter leaves it out
#[gtest]
#[tokio::test]
async fn n_snp_cre_9518_a_split_temporal_capture_counts_last_n_among_the_instances_that_meet_q() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let hourly = |values: &[i64], first: u32| -> Vec<Reading> {
        let hours = first..;
        values
            .iter()
            .zip(hours)
            .map(|(value, hour)| Reading::new("temperature", *value, hour))
            .collect()
    };
    let mut rooms = Vec::new();
    for (number, here, there) in [
        (1, hourly(&[1, 9], 8), hourly(&[8, 2], 10)),
        (2, Vec::new(), hourly(&[9, 7, 3], 8)),
        (3, hourly(&[8, 6, 4], 8), Vec::new()),
    ] {
        let room = Room::of(&namespace, number)?;
        for (holder, readings) in [(&broker, here), (&broker_b, there)] {
            if !readings.is_empty() {
                room.hold(holder, &readings).await?;
            }
        }
        rooms.push(room.id);
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let room_type = namespace.entity_type("Room")?;
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let reader = broker.with_accept(Accept::any());
    for (last_n, kept) in [(1, [vec![8], vec![7], vec![6]]), (2, [vec![9, 8], vec![9, 7], vec![8, 6]])] {
        let expected: Vec<_> = rooms.iter().cloned().zip(kept).collect();
        let last = window.clone().with_last_n(NonZeroU64::new(last_n).or_fail()?);
        let snapshot_id = capture(
            &broker,
            &namespace,
            [QueryDocument::temporal_builder(last.clone())
                .entities([room_type.as_str()])
                .q(q::attr("temperature").gt(5).build()?)
                .split_entities(EntitySplitting::Split)
                .build()?],
        )
        .await?;
        let live = reader
            .temporal()
            .query(last)
            .entity_type(&room_type)
            .q(q::attr("temperature").gt(5))
            .split_entities(EntitySplitting::Split)
            .send()
            .await?;
        expect_that!(values_of(live.items(), "temperature")?, eq(&expected), "live with lastN {last_n}");
        expect_that!(
            values(reader.on_snapshot(&snapshot_id).temporal(), &room_type, "temperature", window.clone()).await?,
            eq(&expected),
            "captured with lastN {last_n}"
        );
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
