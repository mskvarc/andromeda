//! A split temporal capture whose source holds more instances than one query gathers fails alone.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::values,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    snapshot_capture::{SnapshotQuery, await_query_problem, await_query_result},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::ErrorType,
    query::{EntitySplitting, q, temporal_query::TemporalQuery},
    snapshot::{ExecutionStatus, QueryDocument, SettledStatus, Snapshot, SnapshotId},
};

/// Pins: a Snapshot on broker-f, which gathers at most 3 attribute instances of its sources for one query, over an
/// inclusive registration of peer broker B, which holds the temperatures 8, 9, 10 and 11 of a Room, with a temporal query
/// of `splitEntities` true and q temperature>9, and the same query without q, settles as `partial`. The execution details
/// of the first are failure with a 403 `TooManyResults` problem whose detail names `federation.query.max_instances`, those
/// of the second success, and the Snapshot holds the four temperatures of the second
/// Clause: 4.12, 5.5.6, 5.7.4.4, 5.16.1.4, 5.2.42
/// Recorded: clause 5.5.6 leaves the threshold of `TooManyResults` to the implementation. The filters of a split query are
/// applied to the aggregated Entities, so Andromeda gathers every instance its sources hold of the window first, up to
/// `federation.query.max_instances`, for a Snapshot as for the live query. A query without a filter is captured page after
/// page, which no such limit bounds
#[gtest]
#[tokio::test]
async fn o_snp_cre_9523_a_split_temporal_capture_past_the_instances_one_query_gathers_fails_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let bounded = broker::client(BrokerRole::F)?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let readings: Vec<Reading> = (8..=11).map(|hour| Reading::new("temperature", i64::from(hour), hour)).collect();
    room.hold(&broker_b, &readings).await?;
    bounded
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&bounded).registration(&namespace.registration_id(1)?);
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let asked = || {
        QueryDocument::temporal_builder(window.clone())
            .entities([room.entity_type.as_str()])
            .split_entities(EntitySplitting::Split)
    };
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .temporal_queries([asked().q(q::attr("temperature").gt(9).build()?).build()?, asked().build()?])
        .build()?;
    bounded.snapshots().create(&snapshot).send().await?;
    let problem = await_query_problem(&bounded, &snapshot_id, SettledStatus::Partial, SnapshotQuery::Temporal(0)).await?;
    expect_that!(problem.error_type, some(eq(&ErrorType::TooManyResults)));
    expect_that!(problem.status, some(eq(403)));
    expect_that!(problem.detail, some(contains_substring("federation.query.max_instances")));
    let unfiltered = await_query_result(&bounded, &snapshot_id, SettledStatus::Partial, SnapshotQuery::Temporal(1)).await?;
    expect_that!(unfiltered.result_status, eq(ExecutionStatus::Success));
    let reader = bounded.with_accept(Accept::any());
    expect_that!(
        values(reader.on_snapshot(&snapshot_id).temporal(), &room.entity_type, "temperature", window.clone()).await?,
        eq(&vec![(room.id.clone(), vec![8, 9, 10, 11])])
    );
    bounded.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
