//! A Snapshot of two temporal queries holds an instance both retrieve once.

use andromeda_test_suite::{
    broker,
    captured_rooms::capture,
    namespace::Namespace,
    room_readings::{Reading, Room},
    shared_instance::expect_captured,
};
use googletest::prelude::*;
use ngsi_ld::{query::temporal_query::TemporalQuery, snapshot::QueryDocument};

/// Pins: a Room holds the temperatures 1 of 08:00, 2 of 12:00 and 3 of 20:00, none written with an `instanceId`. A
/// Snapshot with a temporal query from 00:00 and one from 10:00, of which both retrieve the 2 and the 3, holds three
/// temperatures
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.2.2
#[gtest]
#[tokio::test]
async fn n_snp_cre_9534_an_instance_two_queries_retrieve_is_stored_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let readings = [(1, 8), (2, 12), (3, 20)].map(|(value, hour)| Reading::new("temperature", value, hour));
    room.hold(&broker, &readings).await?;
    let queries = ["2026-11-06T00:00:00Z", "2026-11-06T10:00:00Z"]
        .into_iter()
        .map(|opening| {
            let window = TemporalQuery::after(opening.parse()?);
            Ok(QueryDocument::temporal_builder(window).entities([room.entity_type.as_str()]).build()?)
        })
        .collect::<Result<Vec<_>>>()?;
    let snapshot_id = capture(&broker, &namespace, queries).await?;
    expect_captured(&broker, &snapshot_id, &room, 3, &[(8, Some(1)), (12, Some(2)), (20, Some(3))]).await?;
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
