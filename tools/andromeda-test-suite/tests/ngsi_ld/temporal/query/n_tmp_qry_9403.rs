//! A dense disjoint temporal page of a fleet lists its first hundred matches in identifier order.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Upserted, rectangle_polygon::rectangle_polygon};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{
        GeoProperty,
        NgsiLdMediaType,
        Output,
        evolution::TemporalEntity,
        geometry::{Position, Shape},
    },
    query::{geoquery, temporal_query},
};

/// Vehicles in the fleet, written in identifier order.
const FLEET: usize = 130;

/// Every Vehicle whose position in identifier order is a multiple of this one reports from inside the square.
const INSIDE_EVERY: usize = 13;

/// Pins: 130 Vehicles of one type, identified in the order they are written, each observed once at 12:30, every
/// thirteenth of them (the first included) at 4.5, 52.5 and the other 120 at 4.6, 52.6, answer Query Temporal
/// Evolution of Entities between 12:00 and 13:00 disjoint from a square 0.02 degree wide around 4.5, 52.5 with limit
/// 100 by the first 100 of the 120 in identifier order, a total of 120 and a next Link, and the same query with offset
/// 100 by the last 20 in identifier order and no next Link: 46 of the first 50 Vehicles match and the hundredth match
/// is the 109th Vehicle, so the first page reaches past the fiftieth, and both pages together list every match once
/// Clause: 5.7.4.4, 4.10, 4.11, 5.5.9
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9403_a_dense_disjoint_page_of_a_fleet_lists_its_first_hundred_in_identifier_order() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let inside = || -> Result<Shape> { Ok(Shape::Point(Position::try_new(4.5, 52.5)?)) };
    let outside = || -> Result<Shape> { Ok(Shape::Point(Position::try_new(4.6, 52.6)?)) };
    let mut disjoint = Vec::new();
    for index in 0..FLEET {
        let id = namespace.urn("Vehicle", format!("{index:03}"))?;
        let position = if index % INSIDE_EVERY == 0 { inside()? } else { outside()? };
        let evolution = TemporalEntity::builder()
            .id(id.clone())
            .entity_type(vehicle_type.clone())
            .geo_property("location", GeoProperty::builder(position).observed_at("2026-03-10T12:30:00Z".parse()?))
            .build()?;
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
        if index % INSIDE_EVERY != 0 {
            disjoint.push(id);
        }
    }
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let window = temporal_query::between("2026-03-10T12:00:00Z".parse()?, "2026-03-10T13:00:00Z".parse()?);
    let square = rectangle_polygon(4.49, 52.49, 4.51, 52.51)?;
    let page = async |offset: u32| {
        json.temporal()
            .query(window.clone())
            .geo_q(geoquery::disjoint(square.clone()))
            .entity_type(&vehicle_type)
            .limit(100)
            .offset(offset)
            .count(ResultsCount::Include)
            .send()
            .await
    };
    let first = page(0).await?;
    let second = page(100).await?;
    let listed = |items: &[TemporalEntity<Output>]| items.iter().map(|evolution| evolution.id.clone()).collect::<Vec<_>>();
    expect_that!(listed(first.items()), eq(&disjoint[..100]));
    expect_that!(first.total(), some(eq(120)));
    expect_that!(first.next(), some(anything()));
    expect_that!(listed(second.items()), eq(&disjoint[100..]));
    expect_that!(second.total(), some(eq(120)));
    expect_that!(second.next(), none());
    Ok(())
}
