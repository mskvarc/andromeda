//! Every batch write answering 204 carries no content length.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Done, problem::no_content};
use googletest::prelude::*;
use ngsi_ld::model::{Entity, EntityFragment};

/// Pins: Batch Entity Upsert of Entities that all exist, Batch Entity Update, Batch Entity Merge and Batch Entity
/// Delete, each succeeding for every Entity, answer 204 with no body and no Content-Length header
/// Clause: 6.3.6, 6.15.3.1, 6.16.3.1, 6.17.3.1, 6.31.3.1
#[gtest]
#[tokio::test]
async fn n_cmn_hdr_9138_every_batch_write_answering_204_carries_no_content_length() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let responses = broker.with_responses();
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_1_id = namespace.urn("Vehicle", 1)?;
    let vehicle_2_id = namespace.urn("Vehicle", 2)?;
    let vehicles = [
        Entity::builder()
            .id(vehicle_1_id.clone())
            .entity_type(vehicle_type.clone())
            .property("speed", 80)
            .build()?,
        Entity::builder()
            .id(vehicle_2_id.clone())
            .entity_type(vehicle_type.clone())
            .property("speed", 70)
            .build()?,
    ];
    broker.entities().batch_create(&vehicles).send().await?.done()?;
    let answer = responses.entities().batch_upsert(&vehicles).send().await;
    expect_that!(&answer, no_content(), "Batch Entity Upsert");
    let updates = [
        EntityFragment::for_entity(vehicle_1_id.clone(), vehicle_type.clone())
            .property("speed", 81)
            .build()?,
        EntityFragment::for_entity(vehicle_2_id.clone(), vehicle_type.clone())
            .property("speed", 71)
            .build()?,
    ];
    let answer_2 = responses.entities().batch_update(&updates).send().await;
    expect_that!(&answer_2, no_content(), "Batch Entity Update");
    let merges = [
        EntityFragment::for_entity(vehicle_1_id.clone(), vehicle_type.clone())
            .property("brandName", "BMW")
            .build()?,
        EntityFragment::for_entity(vehicle_2_id.clone(), vehicle_type)
            .property("brandName", "Audi")
            .build()?,
    ];
    let answer_3 = responses.entities().batch_merge(&merges).send().await;
    expect_that!(&answer_3, no_content(), "Batch Entity Merge");
    let answer_4 = responses.entities().batch_delete(&[vehicle_1_id, vehicle_2_id]).send().await;
    expect_that!(&answer_4, no_content(), "Batch Entity Delete");
    Ok(())
}
