//! An instance whose ring closes on a negative zero is stored.

use andromeda_test_suite::{
    broker,
    evolution_matcher::has_evolution,
    namespace::Namespace,
    negative_zero_ring::{closed_square_value, negative_zero_square},
    nth::nth,
    outcome::Upserted,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{GeoProperty, NgsiLdMediaType, evolution::TemporalEntity},
};

/// Pins: Create or Update Temporal Evolution with a `footprint` instance observed at 2020-10-01T12:00:00Z holding the
/// Polygon whose ring opens on `[0,0]` and closes on `[-0,0.0]` answers 201, and Retrieve Temporal Evolution answers
/// that one instance as the square from `[0,0]` to `[10,10]` whose ring of five positions ends on `[0,0]`
/// Clause: 4.7.1, 4.7.2, 5.6.11
/// Recorded: IETF RFC 7946 section 3.1.6 requires the first and last positions of a linear ring to contain identical
/// values and only recommends an identical representation; `-0` and `0` are one value, so the ring is closed
#[gtest]
#[tokio::test]
async fn n_tmp_ups_9097_an_instance_whose_ring_closes_on_a_negative_zero_is_stored() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let footprint_probe_id = namespace.urn("FootprintProbe", "negative-zero")?;
    let footprint_probe = TemporalEntity::builder()
        .id(footprint_probe_id.clone())
        .entity_type(namespace.entity_type("FootprintProbe")?)
        .geo_property(
            "footprint",
            GeoProperty::builder(negative_zero_square()?).observed_at("2020-10-01T12:00:00Z".parse()?),
        )
        .build()?;
    broker.temporal().create_or_update(&footprint_probe).send().await?.created()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&footprint_probe_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_evolution("footprint", all!(len(eq(1)), nth(0, closed_square_value()))));
    Ok(())
}
