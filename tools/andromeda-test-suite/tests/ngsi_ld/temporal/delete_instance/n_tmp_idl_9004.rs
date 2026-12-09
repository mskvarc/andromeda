//! The other Relationship instance keeps its instance id.

use andromeda_test_suite::{
    attribute_matcher::relationship,
    broker,
    evolution_matcher::{has_evolution, instance_id_where},
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{AttributeName, NgsiLdMediaType, Relationship, evolution::TemporalEntity},
};

/// Pins: Each of two instances of the Relationship owner carries an `instanceId` of its own, Delete Attribute
/// instance of the first answers 204, and the Temporal Evolution holds the second instance alone, under the
/// `instanceId` it had before
/// Clause: 4.5.3.2, 4.5.8, 5.6.15
#[gtest]
#[tokio::test]
async fn n_tmp_idl_9004_the_other_relationship_instance_keeps_its_instance_id() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", "owner-deleted")?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let first_owner_id = namespace.urn("Person", "first")?;
    let second_owner_id = namespace.urn("Person", "second")?;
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
    let doomed = instance_id_where(evolution, &owner, relationship().object(first_owner_id))?;
    let surviving = instance_id_where(evolution, &owner, relationship().object(second_owner_id.clone()))?;
    expect_that!(&doomed, not(eq(&surviving)));
    broker.temporal().delete_instance(&vehicle_id, &owner, &doomed).send().await?;
    let retrieved_2 = json.temporal().retrieve(&vehicle_id).send().await?;
    expect_that!(
        retrieved_2.body(),
        has_evolution(
            "owner",
            all!(len(eq(1)), nth(0, relationship().object(second_owner_id).instance_id(&surviving)))
        )
    );
    Ok(())
}
