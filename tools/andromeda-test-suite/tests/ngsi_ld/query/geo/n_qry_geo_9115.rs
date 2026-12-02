//! A geo page beside a rare unkeyed q, walked by cursor, answers every match the counted page answers, in identifier
//! order.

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
    query::{Locality, builders::SelectorTypeBuilder, geoquery, q},
};

/// The columns of the grid of Vehicles.
const COLUMNS: u32 = 40;

/// The columns of the grid the box holds, from the first.
const BOXED_COLUMNS: u32 = 30;

/// The rows of the grid of Vehicles.
const ROWS: u32 = 50;

/// The degrees between two neighbours of the grid, along either axis.
const SPACING: f64 = 0.0005;

/// How many Entities one Batch Create carries.
const BATCH: usize = 400;

/// The point of the grid at `column` and `row`, from (14.40, 46.00).
fn at(column: u32, row: u32) -> Result<Position> {
    Ok(Position::try_new(14.40 + SPACING * f64::from(column), 46.00 + SPACING * f64::from(row))?)
}

/// Whether the Vehicle at `column` and `row` holds the status "rare": every hundredth of the grid.
const fn rare(column: u32, row: u32) -> bool {
    (column * ROWS + row).is_multiple_of(100)
}

/// The box holding the first [`BOXED_COLUMNS`] columns of the grid, its sides between the grid's points.
fn boxed() -> Result<Shape> {
    let (west, south) = (14.40 - SPACING / 2.0, 46.00 - SPACING / 2.0);
    let (east, north) = (west + SPACING * f64::from(BOXED_COLUMNS), south + SPACING * f64::from(ROWS));
    Ok(Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(vec![
        Position::try_new(west, south)?,
        Position::try_new(east, south)?,
        Position::try_new(east, north)?,
        Position::try_new(west, north)?,
        Position::try_new(west, south)?,
    ])?])?))
}

/// Pins: among 2 000 Vehicles on a 40 by 50 grid 0.0005 degrees apart from (14.40, 46.00), every hundredth with status
/// "rare" and the others "common", Query Entities of type Vehicle within a box holding the first 30 columns of the grid
/// with q status~=".*ar.*", count=true and limit 1000, answers the 15 rare Vehicles inside the box and a total of 15;
/// walked by cursor from an empty `cursor` four at a time it answers the same Vehicles in the same order
/// Clause: 4.9, 4.10, 5.5.9.1, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_geo_9115_a_geo_page_with_a_rare_unkeyed_q_answers_every_match() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let status = namespace.attribute("status")?;
    let entities = (0..COLUMNS)
        .flat_map(|column| (0..ROWS).map(move |row| (column, row)))
        .map(|(column, row)| -> Result<Entity<Input>> {
            Ok(Entity::builder()
                .id(namespace.urn("Vehicle", format!("{column:02}-{row:02}"))?)
                .entity_type(vehicle_type.clone())
                .property(status.clone(), if rare(column, row) { "rare" } else { "common" })
                .geo_property("location", Shape::Point(at(column, row)?))
                .build()?)
        })
        .collect::<Result<Vec<_>>>()?;
    for batch in entities.chunks(BATCH) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let unanchored = ".*ar.*";

    let counted = json
        .entities()
        .query()
        .entity_type(&vehicle_type)
        .geo_q(geoquery::within(boxed()?))
        .q(q::attr(&status).matches(unanchored))
        .limit(1000)
        .count(ResultsCount::Include)
        .send()
        .await?;
    let matched: Vec<EntityId> = counted.items().iter().map(|entity| entity.id.clone()).collect();
    expect_that!(matched.len(), eq(15));
    expect_that!(counted.total(), some(eq(15)));

    let selector = SelectorTypeBuilder::from(&vehicle_type).build()?;
    let within = geoquery::within(boxed()?).build()?;
    let rare_status = q::attr(&status).matches(unanchored).build()?;
    let walk = QueryEntities::builder()
        .entity_type(&selector)
        .geo_q(&within)
        .q(&rare_status)
        .locality(Locality::Local)
        .limit(4)
        .format(Lossless::Normalized)
        .build();
    let walked: Vec<EntityId> = cursor_walk::walked_entities(&json, &walk).await?.into_iter().map(|entity| entity.id).collect();
    expect_that!(walked, eq(&matched));
    Ok(())
}
