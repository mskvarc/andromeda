//! Vehicles outside a city polygon, walked by cursor, are every match the counted page answers, in identifier order.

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

/// The columns of the grid of Vehicles inside the city.
const COLUMNS: u32 = 33;

/// The rows of the grid of Vehicles inside the city.
const ROWS: u32 = 30;

/// How many Vehicles stand outside the city.
const OUTSIDE: u32 = 10;

/// How many Entities one Batch Create carries.
const BATCH: usize = 400;

/// The city: the square from (14.40, 46.00) to (14.42, 46.02).
fn city() -> Result<Shape> {
    Ok(Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(vec![
        Position::try_new(14.40, 46.00)?,
        Position::try_new(14.42, 46.00)?,
        Position::try_new(14.42, 46.02)?,
        Position::try_new(14.40, 46.02)?,
        Position::try_new(14.40, 46.00)?,
    ])?])?))
}

/// Pins: among 990 Vehicles on a 33 by 30 grid 0.0005 degrees apart from (14.4025, 46.0025), inside the city square
/// from (14.40, 46.00) to (14.42, 46.02), and 10 Vehicles north-east of it, Query Entities of type Vehicle disjoint from the
/// city with count=true and limit 1000 answers the 10 outside and a total of 10; walked by cursor from an empty
/// `cursor` three at a time it answers the same Vehicles in the same order
/// Clause: 4.10, 5.5.9.1, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_geo_9116_vehicles_outside_a_city_polygon_page_through_every_match() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle = |suffix: String, longitude: f64, latitude: f64| -> Result<Entity<Input>> {
        Ok(Entity::builder()
            .id(namespace.urn("Vehicle", suffix)?)
            .entity_type(vehicle_type.clone())
            .geo_property("location", Shape::Point(Position::try_new(longitude, latitude)?))
            .build()?)
    };
    let mut entities = (0..COLUMNS)
        .flat_map(|column| (0..ROWS).map(move |row| (column, row)))
        .map(|(column, row)| {
            vehicle(
                format!("in-{column:02}-{row:02}"),
                14.4025 + 0.0005 * f64::from(column),
                46.0025 + 0.0005 * f64::from(row),
            )
        })
        .collect::<Result<Vec<_>>>()?;
    for index in 0..OUTSIDE {
        entities.push(vehicle(format!("out-{index:02}"), 14.45 + 0.001 * f64::from(index), 46.05)?);
    }
    for batch in entities.chunks(BATCH) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let outside = (0..OUTSIDE)
        .map(|index| namespace.urn("Vehicle", format!("out-{index:02}")))
        .collect::<Result<Vec<EntityId>, _>>()?;

    let counted = json
        .entities()
        .query()
        .entity_type(&vehicle_type)
        .geo_q(geoquery::disjoint(city()?))
        .limit(1000)
        .count(ResultsCount::Include)
        .send()
        .await?;
    let matched: Vec<EntityId> = counted.items().iter().map(|entity| entity.id.clone()).collect();
    expect_that!(matched, eq(&outside));
    expect_that!(counted.total(), some(eq(u64::from(OUTSIDE))));

    let selector = SelectorTypeBuilder::from(&vehicle_type).build()?;
    let disjoint = geoquery::disjoint(city()?).build()?;
    let walk = QueryEntities::builder()
        .entity_type(&selector)
        .geo_q(&disjoint)
        .locality(Locality::Local)
        .limit(3)
        .format(Lossless::Normalized)
        .build();
    let walked: Vec<EntityId> = cursor_walk::walked_entities(&json, &walk).await?.into_iter().map(|entity| entity.id).collect();
    expect_that!(walked, eq(&matched));
    Ok(())
}
