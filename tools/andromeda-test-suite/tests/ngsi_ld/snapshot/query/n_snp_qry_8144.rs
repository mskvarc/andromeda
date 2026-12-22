//! An aggregated read under a snapshot is reduced to its projection.

use andromeda_test_suite::{
    broker,
    eventually::retried,
    namespace::Namespace,
    outcome::Upserted,
    projected_rooms::{Lists, hourly, members, room},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{NgsiLdMediaType, evolution::AggregationMethod},
    snapshot::{QueryDocument, Snapshot, SnapshotId, SnapshotStatus},
};

/// Pins: Retrieve Temporal Evolution and Query Temporal Evolution of Entities as `aggregatedValues` with
/// NGSILD-Snapshot answer the Snapshot's Room with only `id`, `type` and temperature under pick=id,type,temperature and
/// with only temperature under pick=temperature
/// Clause: 5.5.15, 5.7.3.5, 5.7.4.5, 4.21, 4.5.19
#[gtest]
#[tokio::test]
async fn n_snp_qry_8144_an_aggregated_read_under_a_snapshot_is_reduced_to_its_projection() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .query(QueryDocument::builder().entities([room_type.as_str()]).build()?)
        .build()?;
    broker.snapshots().create(&snapshot).send().await?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    retried(async || {
        let captured = json.snapshots().retrieve(&snapshot_id).send().await?;
        verify_that!(captured.status(), eq("empty".parse::<SnapshotStatus>()?))?;
        Ok(())
    })
    .await?;
    let evolution = room(&room_id, &room_type, 21, 40)?;
    broker
        .on_snapshot(&snapshot_id)
        .temporal()
        .create_or_update(&evolution)
        .send()
        .await?
        .created()?;
    for (lists, kept) in [
        (Lists::picking("id,type,temperature")?, vec!["id", "type", "temperature"]),
        (Lists::picking("temperature")?, vec!["temperature"]),
    ] {
        let retrieved = json
            .on_snapshot(&snapshot_id)
            .temporal()
            .retrieve_projected_aggregated(&room_id)
            .selection(hourly(AggregationMethod::Max)?)
            .maybe_pick(lists.pick.clone())
            .send()
            .await?;
        expect_that!(members(retrieved.body()), eq(&kept), "under {lists:?}");
        let page = json
            .on_snapshot(&snapshot_id)
            .temporal()
            .query_projected_aggregated(hourly(AggregationMethod::Max)?)
            .entity_type(&room_type)
            .maybe_pick(lists.pick.clone())
            .send()
            .await?;
        expect_that!(page.items(), len(eq(1)), "under {lists:?}");
        expect_that!(members(page.items().first().or_fail()?), eq(&kept), "under {lists:?}");
    }
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
