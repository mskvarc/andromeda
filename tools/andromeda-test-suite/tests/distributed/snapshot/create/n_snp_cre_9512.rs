//! A temporal capture counts lastN over the datasets of an Attribute as the live query of the collection does.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{http::headers::Accept, query::temporal_query::TemporalQuery, snapshot::QueryDocument};
use std::num::NonZeroU64;

/// Pins: a Snapshot whose one temporal query has `lastN` 2, over an inclusive registration of peer broker B, holds the
/// temperatures the same query answers live: of a Room with the temperatures 8, 9 and 10 by default and 11, 12 and 13 in
/// the dataset a, each observed at its hour, those of 12:00 and 13:00, whether broker B holds it alone, broker A holds it
/// alone, or each holds a part of both datasets
/// Clause: 5.16.1.4, 5.7.4.4, 5.2.21, 4.5.5
/// Recorded: "only the last n instances, per Attribute, per Entity" names no `datasetId`, and a collection a Context
/// Source contributed to counts the instances of an Attribute over every dataset
#[gtest]
#[tokio::test]
async fn n_snp_cre_9512_a_temporal_capture_counts_the_last_n_over_the_datasets_as_the_live_query_does() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let dataset = namespace.dataset_id("Dataset", "a")?;
    let at_hours = |hours: &[u32]| -> Vec<Reading> {
        let reading = |hour: u32| Reading::new("temperature", i64::from(hour), hour);
        hours
            .iter()
            .map(|hour| if *hour > 10 { reading(*hour).within(&dataset) } else { reading(*hour) })
            .collect()
    };
    let mut expected = Vec::new();
    for (number, here, there) in [
        (1, &[][..], &[8, 9, 10, 11, 12, 13][..]),
        (2, &[8, 9, 10, 11, 12, 13], &[]),
        (3, &[8, 9, 13], &[10, 11, 12]),
    ] {
        let room = Room::of(&namespace, number)?;
        for (holder, hours) in [(&broker, here), (&broker_b, there)] {
            if !hours.is_empty() {
                room.hold(holder, &at_hours(hours)).await?;
            }
        }
        expected.push((room.id, vec![12, 13]));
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
    let last_two = window.clone().with_last_n(NonZeroU64::new(2).or_fail()?);
    let snapshot_id = capture(
        &broker,
        &namespace,
        [QueryDocument::temporal_builder(last_two.clone()).entities([rooms.as_str()]).build()?],
    )
    .await?;
    let reader = broker.with_accept(Accept::any());
    expect_that!(values(reader.temporal(), &rooms, "temperature", last_two).await?, eq(&expected), "live");
    expect_that!(
        values(reader.on_snapshot(&snapshot_id).temporal(), &rooms, "temperature", window).await?,
        eq(&expected),
        "captured"
    );
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
