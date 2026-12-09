//! A modified Relationship instance keeps its instance id and the other instance is unchanged.

use andromeda_test_suite::{
    attribute_matcher::relationship,
    broker,
    evolution_matcher::{has_evolution, instance_id_where},
    namespace::Namespace,
    outcome::Upserted,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Attribute, AttributeName, NgsiLdMediaType, Relationship, evolution::TemporalEntity},
};

/// Pins: Each of two instances of the Relationship owner carries an `instanceId` of its own, and Modify Attribute
/// instance of the first, addressed by its `instanceId`, replaces that instance only: it reads back with the new
/// object under the same `instanceId`, and the second instance keeps its object and its `instanceId`
/// Clause: 4.5.3.2, 4.5.8, 5.6.14
#[gtest]
#[tokio::test]
async fn n_tmp_mod_9008_a_modified_relationship_instance_keeps_its_instance_id() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", "owner-modified")?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let first_owner_id = namespace.urn("Person", "first")?;
    let second_owner_id = namespace.urn("Person", "second")?;
    let new_owner_id = namespace.urn("Person", "new")?;
    let vehicle_evolution = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type)
        .relationship(
            "owner",
            Relationship::builder(first_owner_id.clone()).observed_at("2021-01-01T00:00:00Z".parse()?),
        )
        .relationship(
            "owner",
            Relationship::builder(second_owner_id.clone()).observed_at("2021-01-02T00:00:00Z".parse()?),
        )
        .build()?;
    broker.temporal().create_or_update(&vehicle_evolution).send().await?.created()?;
    let owner: AttributeName = "owner".parse()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let retrieved = json.temporal().retrieve(&vehicle_id).send().await?;
    let evolution = retrieved.body();
    expect_that!(evolution, has_evolution("owner", len(eq(2))));
    let modified = instance_id_where(evolution, &owner, relationship().object(first_owner_id))?;
    let untouched = instance_id_where(evolution, &owner, relationship().object(second_owner_id.clone()))?;
    expect_that!(&modified, not(eq(&untouched)));
    let instance = Attribute::from(
        Relationship::builder(new_owner_id.clone())
            .observed_at("2021-01-01T00:00:00Z".parse()?)
            .build()?,
    );
    broker.temporal().modify_instance(&vehicle_id, &owner, &modified, &instance).send().await?;
    let retrieved_2 = json.temporal().retrieve(&vehicle_id).send().await?;
    expect_that!(
        retrieved_2.body(),
        has_evolution(
            "owner",
            all!(
                len(eq(2)),
                contains(relationship().object(new_owner_id).instance_id(&modified)),
                contains(relationship().object(second_owner_id).instance_id(&untouched))
            )
        )
    );
    Ok(())
}
