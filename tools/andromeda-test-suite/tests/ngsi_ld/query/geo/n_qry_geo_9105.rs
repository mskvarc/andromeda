//! A counted keyed query beside a geo-query, past twelve hundred far holders of its term, totals only the holders
//! inside.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{
        Entity,
        EntityId,
        Input,
        NgsiLdMediaType,
        geometry::{LinearRing, Polygon, Position, Shape},
    },
    query::{geoquery, q},
};

/// How many Stations holding the keyed term lie far from the triangle and sort before every other Entity of the test:
/// more index entries than a keyed page counts before it walks, and more Entities than its short walk visits.
const FAR_HOLDERS: u32 = 1_200;

/// How many Entities one Batch Create carries.
const BATCH: usize = 400;

/// The triangle (10, 45), (10.1, 45), (10, 45.1) every query of the test is within.
fn triangle() -> Result<Shape> {
    Ok(Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(vec![
        Position::try_new(10.0, 45.0)?,
        Position::try_new(10.1, 45.0)?,
        Position::try_new(10.0, 45.1)?,
        Position::try_new(10.0, 45.0)?,
    ])?])?))
}

/// A point inside the triangle.
fn inside() -> Result<Shape> {
    Ok(Shape::Point(Position::try_new(10.02, 45.02)?))
}

/// A point inside the triangle's bounding box and outside the triangle.
fn in_its_box() -> Result<Shape> {
    Ok(Shape::Point(Position::try_new(10.08, 45.08)?))
}

/// A point far from the triangle and its bounding box.
fn far() -> Result<Shape> {
    Ok(Shape::Point(Position::try_new(11.0, 46.0)?))
}

/// Pins: beside 1,200 Stations holding status=="fail" located far from the triangle (10,45), (10.1,45), (10,45.1),
/// which sort before every other Entity of the test in identifier order, Query Entities of type Station within the
/// triangle with q status=="fail" and count=true answers, in identifier order, the three holders inside the triangle
/// and a total of 3; it leaves out a holder inside the triangle's bounding box but outside the triangle and a Station
/// inside the triangle whose status is "ok"; with limit 2 it answers the first two holders and the same total
/// Clause: 4.9, 4.10, 5.5.9, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_geo_9105_a_counted_keyed_query_beside_a_geo_query_past_twelve_hundred_far_holders_totals_only_the_holders_inside() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let station_type = namespace.entity_type("Station")?;
    let status = namespace.attribute("status")?;
    let id = |suffix: &str| namespace.urn("Site", suffix);
    let station = |suffix: &str, held: &str, location: Shape| -> Result<Entity<Input>> {
        Ok(Entity::builder()
            .id(id(suffix)?)
            .entity_type(station_type.clone())
            .property(status.clone(), held)
            .geo_property("location", location)
            .build()?)
    };
    let mut entities = (0..FAR_HOLDERS)
        .map(|index| station(&format!("a-far-{index:04}"), "fail", far()?))
        .collect::<Result<Vec<_>>>()?;
    entities.extend([
        station("b-inside", "fail", inside()?)?,
        station("c-in-its-box", "fail", in_its_box()?)?,
        station("d-inside", "fail", inside()?)?,
        station("e-ok", "ok", inside()?)?,
        station("f-inside", "fail", inside()?)?,
    ]);
    for batch in entities.chunks(BATCH) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let holders_inside = ["b-inside", "d-inside", "f-inside"].map(id).into_iter().collect::<Result<Vec<EntityId>, _>>()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));

    let page = json
        .entities()
        .query()
        .entity_type(&station_type)
        .geo_q(geoquery::within(triangle()?))
        .q(q::attr(&status).eq("fail"))
        .limit(20)
        .count(ResultsCount::Include)
        .send()
        .await?;
    expect_that!(page.total(), some(eq(3)));
    expect_that!(page.items(), ids_in_order(&holders_inside));

    let first_two = json
        .entities()
        .query()
        .entity_type(&station_type)
        .geo_q(geoquery::within(triangle()?))
        .q(q::attr(&status).eq("fail"))
        .limit(2)
        .count(ResultsCount::Include)
        .send()
        .await?;
    expect_that!(first_two.total(), some(eq(3)));
    expect_that!(first_two.items(), ids_in_order(holders_inside.get(..2).unwrap_or_default()));
    Ok(())
}
