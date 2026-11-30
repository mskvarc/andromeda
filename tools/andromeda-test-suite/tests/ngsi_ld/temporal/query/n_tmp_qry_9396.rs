//! A temporal near and disjoint geo-query over a window answer by the instances inside it.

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

/// Pins: of two Vehicles, one at 4.5, 52.5 and the other 10 km away at 4.6, 52.6 between 12:00 and 13:00, each also
/// observed at the other's place at 09:00, a temporal geoquery near 4.5, 52.5 with `maxDistance` 2000 between 12:00 and
/// 13:00 answers the first alone, and one disjoint from a square 0.02 degree wide around 4.5, 52.5 answers the second
/// alone: each relation is checked against the instances within the interval alone
/// Clause: 5.7.4.4, 4.10, 4.11
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9396_a_near_and_a_disjoint_query_over_a_window_answer_by_the_instances_inside_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let near_id = namespace.urn("Vehicle", "near")?;
    let far_id = namespace.urn("Vehicle", "far")?;
    let centre = || -> Result<Shape> { Ok(Shape::Point(Position::try_new(4.5, 52.5)?)) };
    let away = || -> Result<Shape> { Ok(Shape::Point(Position::try_new(4.6, 52.6)?)) };
    for (id, earlier, in_window) in [(&near_id, away()?, centre()?), (&far_id, centre()?, away()?)] {
        let evolution = TemporalEntity::builder()
            .id(id.clone())
            .entity_type(vehicle_type.clone())
            .geo_property("location", GeoProperty::builder(earlier).observed_at("2026-03-07T09:00:00Z".parse()?))
            .geo_property("location", GeoProperty::builder(in_window).observed_at("2026-03-07T12:30:00Z".parse()?))
            .build()?;
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    let window = || -> Result<_> { Ok(temporal_query::between("2026-03-07T12:00:00Z".parse()?, "2026-03-07T13:00:00Z".parse()?)) };
    let near = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(window()?)
        .geo_q(geoquery::near_max(2000, centre()?))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(near.items(), len(eq(1)));
    expect_that!(near.items(), nth(0, has_id(&near_id)));
    let disjoint = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(window()?)
        .geo_q(geoquery::disjoint(rectangle_polygon(4.49, 52.49, 4.51, 52.51)?))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(disjoint.items(), len(eq(1)));
    expect_that!(disjoint.items(), nth(0, has_id(&far_id)));
    Ok(())
}
