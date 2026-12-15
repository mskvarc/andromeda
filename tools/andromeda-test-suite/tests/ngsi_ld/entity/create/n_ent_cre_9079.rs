//! A ring closing on a negative zero is closed and stored.

use andromeda_test_suite::{
    broker,
    geometry_members::geo_property_geometry,
    namespace::Namespace,
    negative_zero_ring::{closed_square, negative_zero_square},
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
};

/// Pins: Create Entity with a `location` and an `observationSpace`, each the Polygon whose ring opens on `[0,0]` and
/// closes on `[-0,0.0]`, its other vertices spelled `1E1`, `1.0E+1`, `1.0E1` and `1e1`, answers 201, and Retrieve
/// Entity answers both as the square from `[0,0]` to `[10,10]` whose ring of five positions ends on `[0,0]`
/// Clause: 4.7.1, 4.7.2, 5.6.1
/// Recorded: IETF RFC 7946 section 3.1.6 requires the first and last positions of a linear ring to contain identical
/// values and only recommends an identical representation; `-0` and `0` are one value, so the ring is closed
#[gtest]
#[tokio::test]
async fn n_ent_cre_9079_a_ring_closing_on_a_negative_zero_is_closed_and_stored() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ring_probe_id = namespace.urn("RingProbe", "negative-zero")?;
    let ring_probe = Entity::builder()
        .id(ring_probe_id.clone())
        .entity_type(namespace.entity_type("RingProbe")?)
        .geo_property("location", negative_zero_square()?)
        .geo_property("observationSpace", negative_zero_square()?)
        .build()?;
    broker.entities().create(&ring_probe).send().await?.done()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&ring_probe_id)
        .send()
        .await?;
    let entity = retrieved.body();
    expect_that!(geo_property_geometry(entity, "location"), some(closed_square()));
    expect_that!(geo_property_geometry(entity, "observationSpace"), some(closed_square()));
    Ok(())
}
