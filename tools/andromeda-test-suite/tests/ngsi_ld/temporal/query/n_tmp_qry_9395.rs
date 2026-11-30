//! Only the positions inside the window decide a temporal geo-query at its opening instant.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, nth::nth, outcome::Upserted, rectangle_polygon::rectangle_polygon};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        GeoProperty,
        NgsiLdMediaType,
        evolution::TemporalEntity,
        geometry::{Position, Shape},
    },
    query::{geoquery, temporal_query},
};

/// Pins: of two Vehicles, one inside a square 0.02 degree wide at 10:59 and outside it at 11:01, the other outside
/// at 10:59 and inside at 11:01, a temporal geoquery within the square between 11:00 and 12:00 answers the second
/// alone: `between` includes its opening instant and nothing before it, so the 10:59 positions decide nothing
/// Clause: 5.7.4.4, 4.10, 4.11
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9395_only_the_positions_inside_the_window_decide_at_its_opening_instant() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let left_id = namespace.urn("Vehicle", "left-at-the-opening")?;
    let arrived_id = namespace.urn("Vehicle", "arrived-at-the-opening")?;
    let inside = || -> Result<Shape> { Ok(Shape::Point(Position::try_new(4.5, 52.5)?)) };
    let outside = || -> Result<Shape> { Ok(Shape::Point(Position::try_new(4.6, 52.6)?)) };
    for (id, before, after) in [(&left_id, inside()?, outside()?), (&arrived_id, outside()?, inside()?)] {
        let evolution = TemporalEntity::builder()
            .id(id.clone())
            .entity_type(vehicle_type.clone())
            .geo_property("location", GeoProperty::builder(before).observed_at("2026-03-06T10:59:00Z".parse()?))
            .geo_property("location", GeoProperty::builder(after).observed_at("2026-03-06T11:01:00Z".parse()?))
            .build()?;
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::between("2026-03-06T11:00:00Z".parse()?, "2026-03-06T12:00:00Z".parse()?))
        .geo_q(geoquery::within(rectangle_polygon(4.49, 52.49, 4.51, 52.51)?))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(1)));
    expect_that!(page.items(), nth(0, has_id(&arrived_id)));
    Ok(())
}
