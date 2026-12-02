//! A geo page along a diagonal route, walked by cursor, answers every match the counted page answers, in identifier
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
        geometry::{LineString, Position, Shape},
    },
    query::{Locality, builders::SelectorTypeBuilder, geoquery},
};

/// The columns of the grid of Vehicles.
const COLUMNS: u32 = 40;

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

/// The route along the grid's diagonal, from its first point to its last.
fn route() -> Result<Shape> {
    Ok(Shape::LineString(LineString::try_new(vec![at(0, 0)?, at(COLUMNS - 1, ROWS - 1)?])?))
}

/// Pins: among 2 000 Vehicles on a 40 by 50 grid 0.0005 degrees apart from (14.40, 46.00), Query Entities of type
/// Vehicle near;maxDistance==30 of the route along the grid's diagonal, with count=true and limit 1000, answers more
/// than twenty Vehicles and a total equal to their number; walked by cursor from an empty `cursor` twenty at a time it
/// answers the same Vehicles in the same order
/// Clause: 4.10, 5.5.9.1, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_geo_9113_a_geo_page_along_a_diagonal_route_pages_through_every_match() -> Result<()> {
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
    let route = route()?;

    let counted = json
        .entities()
        .query()
        .entity_type(&vehicle_type)
        .geo_q(geoquery::near_max(30, route.clone()))
        .limit(1000)
        .count(ResultsCount::Include)
        .send()
        .await?;
    let matched: Vec<EntityId> = counted.items().iter().map(|entity| entity.id.clone()).collect();
    expect_that!(matched.len(), gt(20));
    expect_that!(counted.total(), some(eq(u64::try_from(matched.len())?)));

    let selector = SelectorTypeBuilder::from(&vehicle_type).build()?;
    let along = geoquery::near_max(30, route).build()?;
    let walk = QueryEntities::builder()
        .entity_type(&selector)
        .geo_q(&along)
        .locality(Locality::Local)
        .limit(20)
        .format(Lossless::Normalized)
        .build();
    let walked: Vec<EntityId> = cursor_walk::walked_entities(&json, &walk).await?.into_iter().map(|entity| entity.id).collect();
    expect_that!(walked, eq(&matched));
    Ok(())
}
