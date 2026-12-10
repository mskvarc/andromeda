//! Every entity and attribute write answering 204 carries no content length.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Done, problem::no_content};
use googletest::prelude::*;
use ngsi_ld::model::{Attribute, AttributeName, Entity, EntityFragment, Property};

/// Pins: Update Attributes, Append Attributes, Partial Attribute Update, Replace Attribute, Delete Attribute, Merge
/// Entity, Replace Entity, Delete Entity and Purge Entities each answer 204 with no body and no Content-Length header
/// Clause: 6.3.6, 6.4.3.3, 6.5.3.2, 6.5.3.3, 6.5.3.4, 6.6.3.1, 6.6.3.2, 6.7.3.1, 6.7.3.2, 6.7.3.3
#[gtest]
#[tokio::test]
async fn n_cmn_hdr_9137_every_entity_and_attribute_write_answering_204_carries_no_content_length() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let responses = broker.with_responses();
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let truck_type = namespace.entity_type("Truck")?;
    let speed = "speed".parse::<AttributeName>()?;
    let color = "color".parse::<AttributeName>()?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 80)
        .property("brandName", "Mercedes")
        .property("color", "red")
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let updated = EntityFragment::builder().property("speed", 81).build()?;
    let answer = responses.entities().update_attributes(&vehicle_id, &updated).send().await;
    expect_that!(&answer, no_content(), "Update Attributes");
    let appended = EntityFragment::builder().property("fuelLevel", 50).build()?;
    let answer_2 = responses.entities().append_attributes(&vehicle_id, &appended).send().await;
    expect_that!(&answer_2, no_content(), "Append Attributes");
    let patch = Attribute::from(Property::builder(82).build()?).into_patch();
    let answer_3 = responses.entities().update_attribute(&vehicle_id, &speed, patch).send().await;
    expect_that!(&answer_3, no_content(), "Partial Attribute Update");
    let replacement = Attribute::from(Property::builder(83).build()?);
    let answer_4 = responses.entities().replace_attribute(&vehicle_id, &speed, &replacement).send().await;
    expect_that!(&answer_4, no_content(), "Replace Attribute");
    let answer_5 = responses.entities().delete_attribute(&vehicle_id, &color).send().await;
    expect_that!(&answer_5, no_content(), "Delete Attribute");
    let merged = EntityFragment::builder().property("brandName", "BMW").build()?;
    let answer_6 = responses.entities().merge(&vehicle_id, &merged).send().await;
    expect_that!(&answer_6, no_content(), "Merge Entity");
    let replaced = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type)
        .property("speed", 90)
        .build()?;
    let answer_7 = responses.entities().replace(&replaced).send().await;
    expect_that!(&answer_7, no_content(), "Replace Entity");
    let answer_8 = responses.entities().delete(&vehicle_id).send().await;
    expect_that!(&answer_8, no_content(), "Delete Entity");
    let truck = Entity::builder()
        .id(namespace.urn("Truck", 1)?)
        .entity_type(truck_type.clone())
        .property("speed", 60)
        .build()?;
    broker.entities().create(&truck).send().await?.done()?;
    let answer_9 = responses.entities().purge().entity_type(&truck_type).send().await;
    expect_that!(&answer_9, no_content(), "Purge Entities");
    Ok(())
}
