//! A geo page whose box holds far more Entities than meet its band answers every match in identifier order, whether
//! paged by offset or walked by cursor in either direction, and a geo page every Entity of whose box matches answers
//! each Entity with its Attributes.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    cursor_walk,
    entity_matcher::has_attribute,
    identity_matcher::ids_in_order,
    namespace::Namespace,
    outcome::Done,
};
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

/// How many Stations the test creates.
const STATIONS: u32 = 2_000;

/// How many Entities one Batch Create carries.
const BATCH: usize = 400;

/// Where a Station lies against the band.
enum Placement {
    /// On the diagonal, inside the band.
    OnTheBand,
    /// Far from the band and its bounding box.
    Far,
    /// Inside the band's bounding box, below the band.
    BesideTheBand,
}

/// Where the Station numbered `index` lies: one in fifty on the band, spread through identifier order, a quarter of
/// the rest far, and the others beside the band in its bounding box.
const fn placement(index: u32) -> Placement {
    if index % 50 == 25 {
        Placement::OnTheBand
    } else if index % 4 == 3 {
        Placement::Far
    } else {
        Placement::BesideTheBand
    }
}

/// The band along the diagonal from (10, 45) to (10.1, 45.1), 0.004 degrees wide on each axis.
fn band() -> Result<Shape> {
    let corners = [
        (10.0, 45.0),
        (10.004, 45.0),
        (10.1, 45.096),
        (10.1, 45.1),
        (10.096, 45.1),
        (10.0, 45.004),
        (10.0, 45.0),
    ];
    let ring = corners
        .into_iter()
        .map(|(longitude, latitude)| Ok(Position::try_new(longitude, latitude)?))
        .collect::<Result<Vec<Position>>>()?;
    Ok(Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(ring)?])?))
}

/// The western half of the area the Stations beside the band spread over, its sides between their places.
fn western_half() -> Result<Shape> {
    let corners = [(10.0297, 45.001), (10.0597, 45.001), (10.0597, 45.018), (10.0297, 45.018), (10.0297, 45.001)];
    let ring = corners
        .into_iter()
        .map(|(longitude, latitude)| Ok(Position::try_new(longitude, latitude)?))
        .collect::<Result<Vec<Position>>>()?;
    Ok(Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(ring)?])?))
}

/// Whether the Station numbered `index` lies in the [`western_half`]: beside the band, at one of the first fifty of
/// the hundred longitudes its number spreads it over.
const fn in_western_half(index: u32) -> bool {
    matches!(placement(index), Placement::BesideTheBand) && index * 37 % 100 < 50
}

/// The location of the Station numbered `index`: on the band at its place among the matches, far, or beside the band
/// at a place its number spreads over the box.
fn location(index: u32) -> Result<Shape> {
    let spread = |factor: u32| f64::from(index * factor % 100) / 100.0;
    let (longitude, latitude) = match placement(index) {
        Placement::OnTheBand => {
            let along = 0.0012 + 0.0024 * f64::from(index / 50);
            (10.0 + along, 45.0 + along)
        }
        Placement::Far => (11.0 + spread(37) / 10.0, 46.0 + spread(53) / 10.0),
        Placement::BesideTheBand => (10.03 + 0.06 * spread(37), 45.002 + 0.015 * spread(53)),
    };
    Ok(Shape::Point(Position::try_new(longitude, latitude)?))
}

/// Pins: among 2,000 Stations, 40 on a band along the diagonal from (10,45) to (10.1,45.1) spread through identifier
/// order, about 1,470 inside the band's bounding box beside it and the rest far away, Query Entities of type Station
/// within the band with limit 100 answers the 40 on the band in identifier order, and the same with count=true answers
/// them and a total of 40; with limit 10 and offset 30 it answers the last ten; walked by cursor from an empty `cursor` 15 at
/// a time, without count and with count=true, it answers the first 15, the next 15 and the last 10, walked back by prev links the
/// middle 15 and the first 15, the last page answers the last 15 and its previous page the 15 before them, and every
/// page of the counted walks answers a total of 40; within the western half of the area beside the band, which about
/// a third of the Stations lie in, Query Entities of type Station with limit 20 answers the first 20 of them in
/// identifier order and with offset 20 the next 20, each with its own label, and each page names a next one
/// Clause: 4.10, 5.5.9, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_geo_9106_a_geo_page_whose_box_holds_far_more_entities_than_meet_its_band_answers_every_match_in_identifier_order() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let station_type = namespace.entity_type("Station")?;
    let label = namespace.attribute("label")?;
    let id = |index: u32| namespace.urn("Site", format!("{index:04}"));
    let entities = (0..STATIONS)
        .map(|index| -> Result<Entity<Input>> {
            Ok(Entity::builder()
                .id(id(index)?)
                .entity_type(station_type.clone())
                .property(label.clone(), format!("station {index}"))
                .geo_property("location", location(index)?)
                .build()?)
        })
        .collect::<Result<Vec<_>>>()?;
    for batch in entities.chunks(BATCH) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let on_the_band = (0..STATIONS)
        .filter(|index| matches!(placement(*index), Placement::OnTheBand))
        .map(id)
        .collect::<Result<Vec<EntityId>, _>>()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let band = band()?;
    let entities = json.entities();
    let selector = SelectorTypeBuilder::from(&station_type).build()?;
    let within = geoquery::within(band.clone()).build()?;
    let query = || entities.query().entity_type(&station_type).geo_q(geoquery::within(band.clone()));

    let page = query().limit(100).send().await?;
    expect_that!(page.items(), ids_in_order(&on_the_band));

    let counted = query().limit(100).count(ResultsCount::Include).send().await?;
    expect_that!(counted.total(), some(eq(40)));
    expect_that!(counted.items(), ids_in_order(&on_the_band));

    let deep = query().limit(10).offset(30).send().await?;
    expect_that!(deep.items(), ids_in_order(on_the_band.get(30..).unwrap_or_default()));

    for (count, total) in [(ResultsCount::Unspecified, None), (ResultsCount::Include, Some(40_u64))] {
        let walk = QueryEntities::builder()
            .entity_type(&selector)
            .geo_q(&within)
            .locality(Locality::Local)
            .limit(15)
            .count(count)
            .format(Lossless::Normalized)
            .build();
        let first = cursor_walk::first_page(&json, &walk).await?.page;
        expect_that!(first.items(), ids_in_order(on_the_band.get(..15).unwrap_or_default()));
        expect_that!(first.total(), eq(total));
        let second = json.send(&first.next_page().or_fail()?).await?;
        expect_that!(second.items(), ids_in_order(on_the_band.get(15..30).unwrap_or_default()));
        expect_that!(second.total(), eq(total));
        let third = json.send(&second.next_page().or_fail()?).await?;
        expect_that!(third.items(), ids_in_order(on_the_band.get(30..).unwrap_or_default()));
        expect_that!(third.total(), eq(total));
        expect_that!(third.next(), none());
        let back = json.send(&third.prev_page().or_fail()?).await?;
        expect_that!(back.items(), ids_in_order(on_the_band.get(15..30).unwrap_or_default()));
        expect_that!(back.total(), eq(total));
        let front = json.send(&back.prev_page().or_fail()?).await?;
        expect_that!(front.items(), ids_in_order(on_the_band.get(..15).unwrap_or_default()));
        expect_that!(front.total(), eq(total));
        expect_that!(front.prev(), none());
        let last = json.send(&first.last_page().or_fail()?).await?;
        expect_that!(last.items(), ids_in_order(on_the_band.get(25..).unwrap_or_default()));
        expect_that!(last.total(), eq(total));
        let before_last = json.send(&last.prev_page().or_fail()?).await?;
        expect_that!(before_last.items(), ids_in_order(on_the_band.get(10..25).unwrap_or_default()));
        expect_that!(before_last.total(), eq(total));
    }

    let western: Vec<u32> = (0..STATIONS).filter(|index| in_western_half(*index)).collect();
    for (offset, expected) in (0..).step_by(20).zip(western.chunks(20).take(2)) {
        let page = entities
            .query()
            .entity_type(&station_type)
            .geo_q(geoquery::within(western_half()?))
            .limit(20)
            .offset(offset)
            .send()
            .await?;
        let ids = expected.iter().map(|index| id(*index)).collect::<Result<Vec<EntityId>, _>>()?;
        expect_that!(page.items(), ids_in_order(&ids));
        for (station, index) in page.items().iter().zip(expected) {
            expect_that!(station, has_attribute(label.as_str(), property().value(format!("station {index}"))));
        }
        expect_that!(page.next(), some(anything()));
    }
    Ok(())
}
