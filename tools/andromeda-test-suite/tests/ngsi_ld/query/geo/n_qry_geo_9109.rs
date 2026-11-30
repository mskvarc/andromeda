//! A near geo-query sent right after each write of an entity's location answers by that write.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, nth::nth, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        EntityFragment,
        NgsiLdMediaType,
        geometry::{Position, Shape},
    },
    query::geoquery,
};

/// Pins: Query Entities of a Spot type with near;maxDistance==1000 around (13.38893, 52.534473), each sent at once
/// after the write before it, answers the Spot created at that point, no Spot once Update Attributes has moved it to
/// (14.0, 52.534473), about 41 km away, and the Spot again once Update Attributes has moved it back
/// Clause: 4.10, 5.6.1, 5.6.2, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_qry_geo_9109_a_near_geo_query_sent_right_after_each_location_write_answers_by_that_write() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let spot_type = namespace.entity_type("Spot")?;
    let spot_id = namespace.urn("Spot", "moving")?;
    let reference = Shape::Point(Position::try_new(13.38893, 52.534_473)?);
    let spot = Entity::builder()
        .id(spot_id.clone())
        .entity_type(spot_type.clone())
        .geo_property("location", reference.clone())
        .build()?;
    broker.entities().create(&spot).send().await?.done()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let queried = json.entities();
    let near = || queried.query().entity_type(&spot_type).geo_q(geoquery::near_max(1000, reference.clone()));
    let created = near().send().await?;
    expect_that!(created.items(), len(eq(1)));
    expect_that!(created.items(), nth(0, has_id(&spot_id)));
    let move_out = EntityFragment::builder()
        .geo_property("location", Shape::Point(Position::try_new(14.0, 52.534_473)?))
        .build()?;
    broker.entities().update_attributes(&spot_id, &move_out).send().await?.done()?;
    let moved_out = near().send().await?;
    expect_that!(moved_out.items(), len(eq(0)));
    let move_in = EntityFragment::builder().geo_property("location", reference.clone()).build()?;
    broker.entities().update_attributes(&spot_id, &move_in).send().await?.done()?;
    let moved_in = near().send().await?;
    expect_that!(moved_in.items(), len(eq(1)));
    expect_that!(moved_in.items(), nth(0, has_id(&spot_id)));
    Ok(())
}
