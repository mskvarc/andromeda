//! A small type's page on a named `GeoProperty`, beside a crowd of another type's Entities located in the same place,
//! answers the small type's matches alone, in identifier order.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        EntityId,
        Input,
        NgsiLdMediaType,
        geometry::{LinearRing, Polygon, Position, Shape},
    },
    query::geoquery,
};

/// How many Entities of the small type the test creates.
const RARE: u32 = 30;

/// How many Entities of the crowding type the test creates, every one inside the square.
const CROWD: u32 = 600;

/// How many Entities one Batch Create carries.
const BATCH: usize = 300;

/// The square (8, 47) to (8.1, 47.1) every query of the test is within.
fn square() -> Result<Shape> {
    Ok(Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(vec![
        Position::try_new(8.0, 47.0)?,
        Position::try_new(8.1, 47.0)?,
        Position::try_new(8.1, 47.1)?,
        Position::try_new(8.0, 47.1)?,
        Position::try_new(8.0, 47.0)?,
    ])?])?))
}

/// A point inside the square, the `index`th of a row 0.0001 degrees apart.
fn inside(index: u32) -> Result<Shape> {
    Ok(Shape::Point(Position::try_new(8.01 + 0.0001 * f64::from(index), 47.05)?))
}

/// A point far from the square and its bounding box.
fn far() -> Result<Shape> {
    Ok(Shape::Point(Position::try_new(9.0, 48.0)?))
}

/// Pins: among 30 Rares, every third with `zone` inside the square (8,47) to (8.1,47.1) and the rest with `zone` far
/// from it, beside 600 Crowds with `zone` inside it, Query Entities of type Rare within the square on `zone` answers the
/// 10 Rares inside in identifier order with limit 20, and the first 4 of them with limit 4
/// Clause: 4.10, 5.5.9.1, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_qry_geo_9118_a_small_type_beside_a_crowd_on_a_named_geoproperty_answers_its_own_matches() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let rare_type = namespace.entity_type("Rare")?;
    let zone = namespace.attribute("zone")?;
    let located = |entity_type: &str, index: u32, place: Shape| -> Result<Entity<Input>> {
        Ok(Entity::builder()
            .id(namespace.urn(entity_type, format!("{index:04}"))?)
            .entity_type(namespace.entity_type(entity_type)?)
            .geo_property(zone.clone(), place)
            .build()?)
    };
    let mut entities = (0..RARE)
        .map(|index| located("Rare", index, if index % 3 == 0 { inside(index)? } else { far()? }))
        .collect::<Result<Vec<_>>>()?;
    for index in 0..CROWD {
        entities.push(located("Crowd", index, inside(index)?)?);
    }
    for batch in entities.chunks(BATCH) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let matches = (0..RARE)
        .filter(|index| index % 3 == 0)
        .map(|index| namespace.urn("Rare", format!("{index:04}")))
        .collect::<Result<Vec<EntityId>, _>>()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let queried = json.entities();

    let whole = queried
        .query()
        .entity_type(&rare_type)
        .geo_q(geoquery::within(square()?).geoproperty(&zone))
        .limit(20)
        .send()
        .await?;
    expect_that!(whole.items(), ids_in_order(&matches));
    let first = queried
        .query()
        .entity_type(&rare_type)
        .geo_q(geoquery::within(square()?).geoproperty(&zone))
        .limit(4)
        .send()
        .await?;
    expect_that!(first.items(), ids_in_order(&matches[..4]));
    Ok(())
}
