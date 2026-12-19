//! Every entity map and snapshot write answering 204 carries no content length.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Done, problem::no_content, received_status::ExpectedStatus};
use chrono::{TimeDelta, Utc};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{DateTime, Entity, NgsiLdMediaType, Property},
    registration::EntityMapFragment,
    snapshot::{QueryDocument, Snapshot, SnapshotId},
};

/// Pins: Update `EntityMap`, Delete `EntityMap` and Delete Snapshot each answer 204 with no body and no
/// Content-Length header
/// Clause: 6.3.6, 6.32.3.2, 6.32.3.3, 6.37.3.3
#[gtest]
#[tokio::test]
async fn n_cmn_hdr_9141_every_entity_map_and_snapshot_write_answering_204_carries_no_content_length() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let responses = broker.with_responses();
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let plus_2h: DateTime = (Utc::now() + TimeDelta::hours(2)).format("%Y-%m-%dT%H:%M:%SZ").to_string().parse()?;
    let entities = [Entity::builder()
        .id(namespace.urn("Vehicle", 1)?)
        .entity_type(vehicle_type.clone())
        .property("speed", Property::builder(50).observed_at("2021-01-01T00:00:00Z".parse()?))
        .build()?];
    broker.entities().batch_create(&entities).send().await?.done()?;
    let created = broker
        .with_heads()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entity_maps()
        .create()
        .entity_type(&vehicle_type)
        .send()
        .await?
        .expecting(StatusCode::CREATED)?;
    let map_id = &created.body().id;
    let answer = responses.entity_maps().update(map_id, &EntityMapFragment::new(plus_2h)).send().await;
    expect_that!(&answer, no_content(), "Update EntityMap");
    let answer_2 = responses.entity_maps().delete(map_id).send().await;
    expect_that!(&answer_2, no_content(), "Delete EntityMap");
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .query(QueryDocument::builder().entities([vehicle_type.as_str()]).build()?)
        .build()?;
    broker.snapshots().create(&snapshot).send().await?;
    let answer_3 = responses.snapshots().delete(&snapshot_id).send().await;
    expect_that!(&answer_3, no_content(), "Delete Snapshot");
    Ok(())
}
