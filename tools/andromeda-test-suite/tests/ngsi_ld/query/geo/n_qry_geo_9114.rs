//! A geo page within two distant squares, walked by cursor, answers every match the counted page answers, in
//! identifier order.

use andromeda_test_suite::{broker, cursor_walk, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{QueryEntities, ResultsCount},
    },
    model::{
        Entity,
        EntityId,
        Input,
        Lossless,
        NgsiLdMediaType,
        geometry::{LinearRing, Polygon, Position, Shape},
    },
    query::{Locality, builders::SelectorTypeBuilder, geoquery},
};

/// The columns of the grid of Vehicles.
const COLUMNS: u32 = 40;

/// The rows of the grid of Vehicles.
const ROWS: u32 = 50;

/// The degrees between two neighbours of the grid, along either axis.
const SPACING: f64 = 0.0005;

/// The side of each square, in degrees.
const SIDE: f64 = 0.002;

/// How many Entities one Batch Create carries.
const BATCH: usize = 400;

/// The point of the grid at `column` and `row`, from (14.40, 46.00).
fn at(column: u32, row: u32) -> Result<Position> {
    Ok(Position::try_new(14.40 + SPACING * f64::from(column), 46.00 + SPACING * f64::from(row))?)
}

/// The square of side [`SIDE`] from (`west`, `south`).
fn square(west: f64, south: f64) -> Result<Polygon> {
    Ok(Polygon::try_new(vec![LinearRing::try_new(vec![
        Position::try_new(west, south)?,
        Position::try_new(west + SIDE, south)?,
        Position::try_new(west + SIDE, south + SIDE)?,
        Position::try_new(west, south + SIDE)?,
        Position::try_new(west, south)?,
    ])?])?)
}

/// The two squares at opposite corners of the grid, their sides between its points.
fn two_squares() -> Result<Shape> {
    let far_corner = (14.40 + SPACING * f64::from(COLUMNS - 1), 46.00 + SPACING * f64::from(ROWS - 1));
    Ok(Shape::MultiPolygon(vec![
        square(14.40 + SPACING / 2.0, 46.00 + SPACING / 2.0)?,
        square(far_corner.0 - SIDE - SPACING / 2.0, far_corner.1 - SIDE - SPACING / 2.0)?,
    ]))
}

/// Pins: among 2 000 Vehicles on a 40 by 50 grid 0.0005 degrees apart from (14.40, 46.00), Query Entities of type
/// Vehicle within a `MultiPolygon` of two 0.002 degree squares at opposite corners of the grid, with count=true and limit
/// 1000, answers the 32 Vehicles inside the squares and a total of 32; walked by cursor from an empty `cursor` five at
/// a time it answers the same Vehicles in the same order
/// Clause: 4.10, 5.5.9.1, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_geo_9114_a_geo_page_within_two_distant_squares_pages_through_every_match() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let entities = (0..COLUMNS)
        .flat_map(|column| (0..ROWS).map(move |row| (column, row)))
        .map(|(column, row)| -> Result<Entity<Input>> {
            Ok(Entity::builder()
                .id(namespace.urn("Vehicle", format!("{column:02}-{row:02}"))?)
                .entity_type(vehicle_type.clone())
                .geo_property("location", Shape::Point(at(column, row)?))
                .build()?)
        })
        .collect::<Result<Vec<_>>>()?;
    for batch in entities.chunks(BATCH) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));

    let counted = json
        .entities()
        .query()
        .entity_type(&vehicle_type)
        .geo_q(geoquery::within(two_squares()?))
        .limit(1000)
        .count(ResultsCount::Include)
        .send()
        .await?;
    let matched: Vec<EntityId> = counted.items().iter().map(|entity| entity.id.clone()).collect();
    expect_that!(matched.len(), eq(32));
    expect_that!(counted.total(), some(eq(32)));

    let selector = SelectorTypeBuilder::from(&vehicle_type).build()?;
    let within = geoquery::within(two_squares()?).build()?;
    let walk = QueryEntities::builder()
        .entity_type(&selector)
        .geo_q(&within)
        .locality(Locality::Local)
        .limit(5)
        .format(Lossless::Normalized)
        .build();
    let walked: Vec<EntityId> = cursor_walk::walked_entities(&json, &walk).await?.into_iter().map(|entity| entity.id).collect();
    expect_that!(walked, eq(&matched));
    Ok(())
}
