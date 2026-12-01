//! A counted geo-query with few matches, walked by cursor in either direction, answers the total of every match on
//! each page, alone and beside a q.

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

/// How many Vehicles lie inside the square, few enough that an index of their locations names every match past any
/// cursor of the walks.
const INSIDE: u32 = 12;

/// The square from (10, 45) to (10.1, 45.1) every query of the test is within.
fn square() -> Result<Shape> {
    Ok(Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(vec![
        Position::try_new(10.0, 45.0)?,
        Position::try_new(10.1, 45.0)?,
        Position::try_new(10.1, 45.1)?,
        Position::try_new(10.0, 45.1)?,
        Position::try_new(10.0, 45.0)?,
    ])?])?))
}

/// The point inside the square of the Vehicle numbered `index`, on its diagonal.
fn inside(index: u32) -> Result<Shape> {
    let along = 0.005 + 0.007 * f64::from(index);
    Ok(Shape::Point(Position::try_new(10.0 + along, 45.0 + along)?))
}

/// A point far from the square and its bounding box.
fn far() -> Result<Shape> {
    Ok(Shape::Point(Position::try_new(11.0, 46.0)?))
}

/// Whether the Vehicle numbered `index` holds status "ok": every one but each fourth.
const fn holds_ok(index: u32) -> bool {
    index % 4 != 3
}

/// Pins: among twelve Vehicles inside the square (10,45) to (10.1,45.1), each fourth of them with status "fail" and
/// the others "ok", and two Vehicles far from it, Query Entities of type Vehicle within the square with count=true and
/// limit 3 and an empty `cursor`, walked by next links from the first page to the last and back by prev links to the
/// first, answers the twelve in identifier order and a total of 12 on every page; with q status=="ok" beside the geo-query the same walks
/// answer the nine holders and a total of 9 on every page
/// Clause: 4.10, 5.5.9.1, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_geo_9108_a_counted_geo_query_with_few_matches_walked_by_cursor_both_ways_totals_every_match_on_each_page() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let status = namespace.attribute("status")?;
    let id = |index: u32| namespace.urn("Vehicle", format!("{index:02}"));
    let vehicle = |index: u32, location: Shape| -> Result<Entity<Input>> {
        Ok(Entity::builder()
            .id(id(index)?)
            .entity_type(vehicle_type.clone())
            .property(status.clone(), if holds_ok(index) { "ok" } else { "fail" })
            .geo_property("location", location)
            .build()?)
    };
    let mut entities = (0..INSIDE).map(|index| vehicle(index, inside(index)?)).collect::<Result<Vec<_>>>()?;
    entities.extend([vehicle(INSIDE, far()?)?, vehicle(INSIDE + 1, far()?)?]);
    broker.entities().batch_create(entities.as_slice()).send().await?.done()?;
    let every_inside = (0..INSIDE).map(id).collect::<Result<Vec<EntityId>, _>>()?;
    let ok_inside = (0..INSIDE).filter(|index| holds_ok(*index)).map(id).collect::<Result<Vec<EntityId>, _>>()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let square = square()?;
    let selector = SelectorTypeBuilder::from(&vehicle_type).build()?;
    let within = geoquery::within(square).build()?;
    let cases = [
        ("geo-query", None, every_inside),
        ("geo-query and q", Some(q::attr(&status).eq("ok").build()?), ok_inside),
    ];
    for (name, keyed, expected) in cases {
        let total = Some(u64::try_from(expected.len())?);
        let walk = QueryEntities::builder()
            .entity_type(&selector)
            .geo_q(&within)
            .maybe_q(keyed.as_ref())
            .locality(Locality::Local)
            .limit(3)
            .count(ResultsCount::Include)
            .format(Lossless::Normalized)
            .build();
        let mut page = cursor_walk::first_page(&json, &walk).await?.page;
        expect_that!(page.total(), eq(total), "{name}: the first page");
        let mut forward = vec![page.items().iter().map(|entity| entity.id.clone()).collect::<Vec<EntityId>>()];
        while let Some(request) = page.next_page() {
            page = json.send(&request).await?;
            expect_that!(page.total(), eq(total), "{name}: a next page");
            forward.push(page.items().iter().map(|entity| entity.id.clone()).collect());
        }
        expect_that!(forward.concat(), eq(&expected), "{name}: walked by next links");
        let mut backward = vec![page.items().iter().map(|entity| entity.id.clone()).collect::<Vec<EntityId>>()];
        while let Some(request) = page.prev_page() {
            page = json.send(&request).await?;
            expect_that!(page.total(), eq(total), "{name}: a previous page");
            backward.push(page.items().iter().map(|entity| entity.id.clone()).collect());
        }
        backward.reverse();
        expect_that!(backward, eq(&forward), "{name}: walked back by prev links");
    }
    Ok(())
}
