//! A drop scoped to several datasets deletes the instance of each.

use andromeda_test_suite::{
    attribute_matcher::property,
    attribute_member::Member,
    broker,
    entity_matcher::{has_attribute, has_instances},
    namespace::Namespace,
    outcome::Done,
    problem::answered,
    wire::request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Property},
};

/// Pins: over two Vehicles whose speed has a default instance, one in dataset 1 and one in dataset 2, Purge Entities
/// with drop speed answers 204 and leaves the default instance alone when it names datasets 1 and 2, and the one of
/// dataset 2 alone when it names @none and dataset 1
/// Clause: 5.6.21.4, 6.4.3.3
/// Recorded: Andromeda extension, not v1.9.1: clause 5.6.21.3 gives Purge Entities no datasetId and no deleteAll;
/// the `purge_dataset_scope` extension adds them
#[gtest]
#[tokio::test]
async fn a_ent_prg_0014_a_drop_scoped_to_several_datasets_deletes_the_instance_of_each() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let [dataset_one, dataset_two] = [namespace.dataset_id("Dataset", "1")?, namespace.dataset_id("Dataset", "2")?];
    let default_alone = property().value(10).without(Member::DatasetId);
    let second_alone = property().value(30).dataset_id(dataset_two.clone());
    for (vehicle, named, left) in [
        (1, format!("{dataset_one},{dataset_two}"), default_alone),
        (2, format!("@none,{dataset_one}"), second_alone),
    ] {
        let vehicle_id = namespace.urn("Vehicle", vehicle)?;
        let stored = Entity::builder()
            .id(vehicle_id.clone())
            .entity_type(vehicle_type.clone())
            .property("speed", Property::builder(10))
            .property("speed", Property::builder(20).dataset_id(dataset_one.clone()))
            .property("speed", Property::builder(30).dataset_id(dataset_two.clone()))
            .property("brandName", "Mercedes")
            .build()?;
        broker.entities().create(&stored).send().await?.done()?;
        // Purge Entities defines no datasetId, so the parameter is written as the test needs it.
        let request = request_to(
            &broker,
            Method::DELETE,
            &format!("entities?type={vehicle_type}&id={vehicle_id}&drop=speed&datasetId={named}"),
        )?;
        expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::NO_CONTENT), "{named}");
        let retrieved = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&vehicle_id)
            .send()
            .await?;
        let entity = retrieved.body();
        expect_that!(entity, has_instances("speed", 1), "{named}");
        expect_that!(entity, has_attribute("speed", left), "{named}");
        expect_that!(entity, has_attribute("brandName", property().value("Mercedes")), "{named}");
    }
    Ok(())
}
