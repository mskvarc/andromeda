//! Stations beyond a minimum distance, walked by cursor, are every match the counted page answers, in identifier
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
        geometry::{Position, Shape},
    },
    query::{Locality, builders::SelectorTypeBuilder, geoquery},
};

/// The columns of the grid of Stations near the centre.
const COLUMNS: u32 = 33;

/// The rows of the grid of Stations near the centre.
const ROWS: u32 = 30;

/// How many Stations stand beyond the minimum distance.
const BEYOND: u32 = 10;

/// The minimum distance, in metres: the farthest Station of the grid lies about 1.1 km from the centre, and those
/// beyond it 5.4 to 5.9 km.
const MINIMUM: u32 = 3000;

/// How many Entities one Batch Create carries.
const BATCH: usize = 400;

/// The centre every distance of the test is measured from.
fn centre() -> Result<Shape> {
    Ok(Shape::Point(Position::try_new(14.41, 46.01)?))
}

/// Pins: among 990 Stations on a 33 by 30 grid 0.0005 degrees apart from (14.4025, 46.0025), all within 1.1 km of
/// (14.41, 46.01), and 10 Stations 5.4 to 5.9 km north-east of it, Query Entities of type Station near;minDistance==3000
/// of (14.41, 46.01) with count=true and limit 1000 answers the 10 beyond it and a total of 10; walked by cursor from
/// an empty `cursor` three at a time it answers the same Stations in the same order
/// Clause: 4.10, 5.5.9.1, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_geo_9117_stations_beyond_a_minimum_distance_page_through_every_match() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let station_type = namespace.entity_type("Station")?;
    let station = |suffix: String, longitude: f64, latitude: f64| -> Result<Entity<Input>> {
        Ok(Entity::builder()
            .id(namespace.urn("Station", suffix)?)
            .entity_type(station_type.clone())
            .geo_property("location", Shape::Point(Position::try_new(longitude, latitude)?))
            .build()?)
    };
    let mut entities = (0..COLUMNS)
        .flat_map(|column| (0..ROWS).map(move |row| (column, row)))
        .map(|(column, row)| {
            station(
                format!("near-{column:02}-{row:02}"),
                14.4025 + 0.0005 * f64::from(column),
                46.0025 + 0.0005 * f64::from(row),
            )
        })
        .collect::<Result<Vec<_>>>()?;
    for index in 0..BEYOND {
        entities.push(station(format!("x-far-{index:02}"), 14.45 + 0.001 * f64::from(index), 46.05)?);
    }
    for batch in entities.chunks(BATCH) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let beyond = (0..BEYOND)
        .map(|index| namespace.urn("Station", format!("x-far-{index:02}")))
        .collect::<Result<Vec<EntityId>, _>>()?;

    let counted = json
        .entities()
        .query()
        .entity_type(&station_type)
        .geo_q(geoquery::near_min(MINIMUM, centre()?))
        .limit(1000)
        .count(ResultsCount::Include)
        .send()
        .await?;
    let matched: Vec<EntityId> = counted.items().iter().map(|entity| entity.id.clone()).collect();
    expect_that!(matched, eq(&beyond));
    expect_that!(counted.total(), some(eq(u64::from(BEYOND))));

    let selector = SelectorTypeBuilder::from(&station_type).build()?;
    let far = geoquery::near_min(MINIMUM, centre()?).build()?;
    let walk = QueryEntities::builder()
        .entity_type(&selector)
        .geo_q(&far)
        .locality(Locality::Local)
        .limit(3)
        .format(Lossless::Normalized)
        .build();
    let walked: Vec<EntityId> = cursor_walk::walked_entities(&json, &walk).await?.into_iter().map(|entity| entity.id).collect();
    expect_that!(walked, eq(&matched));
    Ok(())
}
