//! An entity map lifetime sets the expiry that far ahead.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Done, received_status::ExpectedStatus};
use chrono::{TimeDelta, Utc};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Property},
};

/// Pins: Create `EntityMap` for Query Entities with `entityMapLifetime` PT5M answers an `expiresAt` more than 240
/// and at most 300 seconds ahead
/// Clause: 5.14.4.3, 6.4.3.2
/// Recorded: 6.4.3.2 lets the broker override the suggested `entityMapLifetime`; Andromeda honours PT5M
#[gtest]
#[tokio::test]
async fn o_map_qen_0004_an_entity_map_lifetime_sets_the_expiry_that_far_ahead() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let entities = [Entity::builder()
        .id(vehicle_id)
        .entity_type(vehicle_type.clone())
        .property("speed", Property::builder(50).observed_at("2021-01-01T00:00:00Z".parse()?))
        .build()?];
    broker.entities().batch_create(&entities).send().await?.done()?;
    let requested_at = Utc::now();
    let created = broker
        .with_heads()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entity_maps()
        .create()
        .entity_type(&vehicle_type)
        .lifetime("PT5M".parse()?)
        .send()
        .await?
        .expecting(StatusCode::CREATED)?;
    // Read once the map is answered, since the broker stamps its creation up to then.
    let answered_at = Utc::now();
    let expires_at = chrono::DateTime::<Utc>::from(created.body().expires_at);
    expect_that!(expires_at, gt(requested_at + TimeDelta::seconds(240)));
    expect_that!(expires_at, lt(answered_at + TimeDelta::seconds(301)));
    Ok(())
}
