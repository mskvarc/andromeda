//! A geo-query over a union of types names an Entity of both types once and finds a match through a datasetId instance
//! alone, walked by cursor in either direction.

use andromeda_test_suite::{broker, cursor_walk, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryEntities},
    model::{
        Entity,
        EntityId,
        EntityTypeName,
        GeoProperty,
        Input,
        Lossless,
        NgsiLdMediaType,
        geometry::{LinearRing, Polygon, Position, Shape},
    },
    query::{Locality, builders::SelectorTypeBuilder, geoquery, type_selection},
};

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

/// A point far from the triangle and its bounding box.
fn far() -> Result<Shape> {
    Ok(Shape::Point(Position::try_new(11.0, 46.0)?))
}

/// Pins: Query Entities of type Station|Kiosk within the triangle (10,45), (10.1,45), (10,45.1) answers, in identifier
/// order and each once, a Station inside it, an Entity typed both Station and Kiosk inside it, a Kiosk inside it, a
/// Kiosk located far whose location instance with a datasetId lies inside, and a second Station inside it; it leaves
/// out a Tram inside the triangle and a Station far from it; walked by cursor from an empty `cursor` two at a time it answers the first two,
/// the next two and the last one, and the previous pages of the last answer the middle two and then the first two
/// Clause: 4.10, 4.17, 5.5.9.1, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_qry_geo_9107_a_geo_query_over_a_union_of_types_names_an_entity_of_both_once_and_finds_a_dataset_match_walked_by_cursor_both_ways() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let station_type = namespace.entity_type("Station")?;
    let kiosk_type = namespace.entity_type("Kiosk")?;
    let tram_type = namespace.entity_type("Tram")?;
    let id = |suffix: &str| namespace.urn("Site", suffix);
    let located = |suffix: &str, entity_type: &EntityTypeName, location: Shape| -> Result<Entity<Input>> {
        Ok(Entity::builder()
            .id(id(suffix)?)
            .entity_type(entity_type.clone())
            .geo_property("location", location)
            .build()?)
    };
    let entities = [
        located("a-station", &station_type, inside()?)?,
        Entity::builder()
            .id(id("b-both")?)
            .entity_type(vec![station_type.clone(), kiosk_type.clone()])
            .geo_property("location", inside()?)
            .build()?,
        located("c-kiosk", &kiosk_type, inside()?)?,
        Entity::builder()
            .id(id("d-dataset")?)
            .entity_type(kiosk_type.clone())
            .geo_property("location", far()?)
            .geo_property("location", GeoProperty::builder(inside()?).dataset_id(namespace.dataset_id("Dataset", "gps")?))
            .build()?,
        located("e-tram", &tram_type, inside()?)?,
        located("f-far", &station_type, far()?)?,
        located("g-station", &station_type, inside()?)?,
    ];
    broker.entities().batch_create(entities.as_slice()).send().await?.done()?;
    let matched = ["a-station", "b-both", "c-kiosk", "d-dataset", "g-station"]
        .map(id)
        .into_iter()
        .collect::<Result<Vec<EntityId>, _>>()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let triangle = triangle()?;
    let entities = json.entities();
    let selector = SelectorTypeBuilder::from(type_selection::entity_type(&station_type).or(&kiosk_type)).build()?;
    let within = geoquery::within(triangle.clone()).build()?;
    let query = || {
        entities
            .query()
            .entity_type(type_selection::entity_type(&station_type).or(&kiosk_type))
            .geo_q(geoquery::within(triangle.clone()))
    };

    let page = query().limit(20).send().await?;
    expect_that!(page.items(), ids_in_order(&matched));

    let walk = QueryEntities::builder()
        .entity_type(&selector)
        .geo_q(&within)
        .locality(Locality::Local)
        .limit(2)
        .format(Lossless::Normalized)
        .build();
    let first = cursor_walk::first_page(&json, &walk).await?.page;
    expect_that!(first.items(), ids_in_order(matched.get(..2).unwrap_or_default()));
    let second = json.send(&first.next_page().or_fail()?).await?;
    expect_that!(second.items(), ids_in_order(matched.get(2..4).unwrap_or_default()));
    let third = json.send(&second.next_page().or_fail()?).await?;
    expect_that!(third.items(), ids_in_order(matched.get(4..).unwrap_or_default()));
    expect_that!(third.next(), none());
    let back = json.send(&third.prev_page().or_fail()?).await?;
    expect_that!(back.items(), ids_in_order(matched.get(2..4).unwrap_or_default()));
    let front = json.send(&back.prev_page().or_fail()?).await?;
    expect_that!(front.items(), ids_in_order(matched.get(..2).unwrap_or_default()));
    expect_that!(front.prev(), none());
    Ok(())
}
