//! A retrieval whose pick or omit leaves nothing beside a datasetId finds no Entity.

use andromeda_test_suite::{
    body_json::{json_absent, json_exists},
    broker,
    namespace::Namespace,
    outcome::Done,
    raw_call::{call, target},
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::model::{Entity, Property};

/// Pins: Retrieve Entity of a Room whose level has no `datasetId` and whose raw has the dataset b answers 404 with
/// pick=level and the `datasetId` b, and with omit=id,type,raw and the `datasetId` b. With pick=id,level it answers the id
/// alone, and with pick=level and the `datasetId` `@none` the level
/// Clause: 5.7.1.4, 5.7.1.5, 4.21, 4.5.5.1
/// Recorded: "If there is no Attribute instance whose datasetId matches the value of the parameter, the Attribute shall not
/// be returned with the Entity", and what a projection then leaves no member of is no Entity
#[gtest]
#[tokio::test]
async fn n_ent_ret_9863_a_projection_leaving_nothing_beside_a_dataset_finds_no_entity() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let (room_id, dataset) = (namespace.urn("Room", 1)?, namespace.dataset_id("Dataset", "b")?);
    let room = Entity::builder()
        .id(room_id.clone())
        .entity_type(namespace.entity_type("Room")?)
        .property("level", 2)
        .property("raw", Property::builder(1).dataset_id(dataset.clone()))
        .build()?;
    broker.entities().create(&room).send().await?.done()?;
    let (path, named) = (format!("entities/{room_id}"), dataset.to_string());
    let retrieve = async |projection: (&str, &str), dataset: &str| {
        let asking = target(&path, &[projection, ("datasetId", dataset)]);
        call(&broker, Method::GET, &asking, &[("Accept", "application/json")], None).await
    };
    for projection in [("pick", "level"), ("omit", "id,type,raw")] {
        let answer = retrieve(projection, &named).await?;
        expect_that!(answer.status(), eq(StatusCode::NOT_FOUND), "{projection:?}");
    }
    let identified = retrieve(("pick", "id,level"), &named).await?;
    expect_that!(identified.status(), eq(StatusCode::OK));
    expect_that!(identified.body(), json_exists("$.id"));
    expect_that!(identified.body(), json_absent("$.level"));
    let default = retrieve(("pick", "level"), "@none").await?;
    expect_that!(default.status(), eq(StatusCode::OK));
    expect_that!(default.body(), json_exists("$.level"));
    Ok(())
}
