//! A temporal query that asks for aggregates is recorded as one a Snapshot does not support.

use andromeda_test_suite::{
    broker,
    captured_rooms::values,
    cleanup::Cleanup,
    namespace::Namespace,
    room_readings::{Reading, Room},
    snapshot_capture::{SnapshotQuery, await_query_problem, await_query_result},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{ErrorType, evolution::AggregationMethod},
    query::temporal_query::{AggregationMethods, TemporalQuery},
    snapshot::{AggregationParams, ExecutionStatus, QueryDocument, SettledStatus, Snapshot, SnapshotId},
};

/// Pins: a Snapshot has three temporal queries for a Room with the temperatures 20 and 21: one with `aggrMethods` in its
/// `aggrParams`, one with `aggrMethods` and `aggrPeriodDuration` in its `temporalQ`, and one without. It ends partial. The
/// first two record `OperationNotSupported` with the status 422 and a `detail` that says a Snapshot holds no aggregates,
/// and the third the two temperatures
/// Clause: 5.16.1.4, Table 5.2.21-1, Table 5.2.23-1, 5.2.42, 5.5.6
/// Recorded: clause 5.16.1.4 has a Snapshot store what local operations "can then be executed on". An aggregate is no
/// instance, so Andromeda doesn't support the query and executes the others
#[gtest]
#[tokio::test]
async fn n_snp_cre_9544_a_temporal_query_with_an_aggregation_is_recorded_as_not_supported() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    room.hold(&broker, &[Reading::new("temperature", 20, 8), Reading::new("temperature", 21, 9)])
        .await?;
    let _cleanup = Cleanup::of(&broker).entity(&room.id);
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let methods = || AggregationMethods::new([AggregationMethod::Max]).or_fail();
    let hourly = window.clone().with_aggregation_methods(methods()?).with_aggregation_period("PT1H".parse()?);
    let rooms = |query: TemporalQuery| QueryDocument::temporal_builder(query).entities([room.entity_type.as_str()]);
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .temporal_queries([
            rooms(window.clone()).aggregation(AggregationParams::new(methods()?)).build()?,
            rooms(hourly).build()?,
            rooms(window.clone()).build()?,
        ])
        .build()?;
    broker.snapshots().create(&snapshot).send().await?;
    for index in [0, 1] {
        let problem = await_query_problem(&broker, &snapshot_id, SettledStatus::Partial, SnapshotQuery::Temporal(index)).await?;
        expect_that!(problem.error_type, some(eq(&ErrorType::OperationNotSupported)), "query {index}");
        expect_that!(problem.status, some(eq(422)), "query {index}");
        expect_that!(problem.detail, some(contains_substring("holds no aggregates")), "query {index}");
    }
    let plain = await_query_result(&broker, &snapshot_id, SettledStatus::Partial, SnapshotQuery::Temporal(2)).await?;
    expect_that!(plain.result_status, eq(ExecutionStatus::Success));
    let reader = broker.with_accept(Accept::any());
    let captured = values(reader.on_snapshot(&snapshot_id).temporal(), &room.entity_type, "temperature", window).await?;
    expect_that!(captured, eq(&[(room.id.clone(), vec![20, 21])]));
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
