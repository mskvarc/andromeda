//! Every temporal write answering 204 carries no content length.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    evolution_matcher::instance_id_where,
    namespace::Namespace,
    outcome::Upserted,
    problem::no_content,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Attribute,
        AttributeName,
        Input,
        NgsiLdMediaType,
        Property,
        evolution::{TemporalAttributes, TemporalEntity},
    },
};

/// Pins: Create or Update Temporal Evolution of an existing Entity, Add Attributes to Temporal Evolution, Modify
/// Attribute instance, Delete Attribute instance, Delete Attribute from Temporal Evolution and Delete Temporal
/// Evolution each answer 204 with no body and no Content-Length header
/// Clause: 6.3.6, 6.18.3.1, 6.19.3.2, 6.20.3.1, 6.21.3.1, 6.22.3.1, 6.22.3.2
#[gtest]
#[tokio::test]
async fn n_cmn_hdr_9140_every_temporal_write_answering_204_carries_no_content_length() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let responses = broker.with_responses();
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let speed = "speed".parse::<AttributeName>()?;
    let fuel_level = "fuelLevel".parse::<AttributeName>()?;
    let vehicle_evolution = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", Property::builder(120).observed_at("2020-09-01T12:03:00Z".parse()?))
        .property("speed", Property::builder(80).observed_at("2020-09-01T12:05:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&vehicle_evolution).send().await?.created()?;
    let more = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type)
        .property("speed", Property::builder(60).observed_at("2020-09-01T12:07:00Z".parse()?))
        .build()?;
    let answer = responses.temporal().create_or_update(&more).send().await;
    expect_that!(&answer, no_content(), "Create or Update Temporal Evolution of an existing Entity");
    let mut added = TemporalAttributes::<Input>::new();
    added.insert(
        fuel_level.clone(),
        Attribute::from(Property::builder(67).observed_at("2020-09-01T12:03:00Z".parse()?).build()?),
    )?;
    let answer_2 = responses.temporal().add_attributes(&vehicle_id, &added).send().await;
    expect_that!(&answer_2, no_content(), "Add Attributes to Temporal Evolution");
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&vehicle_id)
        .send()
        .await?;
    let evolution = retrieved.body();
    let modified = instance_id_where(evolution, &speed, property().value(120).observed_at("2020-09-01T12:03:00Z".parse()?))?;
    let deleted = instance_id_where(evolution, &speed, property().value(80).observed_at("2020-09-01T12:05:00Z".parse()?))?;
    let instance = Attribute::from(Property::builder(121).observed_at("2020-09-01T12:03:00Z".parse()?).build()?);
    let answer_3 = responses.temporal().modify_instance(&vehicle_id, &speed, &modified, &instance).send().await;
    expect_that!(&answer_3, no_content(), "Modify Attribute instance");
    let answer_4 = responses.temporal().delete_instance(&vehicle_id, &speed, &deleted).send().await;
    expect_that!(&answer_4, no_content(), "Delete Attribute instance");
    let answer_5 = responses.temporal().delete_attribute(&vehicle_id, &fuel_level).send().await;
    expect_that!(&answer_5, no_content(), "Delete Attribute from Temporal Evolution");
    let answer_6 = responses.temporal().delete(&vehicle_id).send().await;
    expect_that!(&answer_6, no_content(), "Delete Temporal Evolution");
    Ok(())
}
