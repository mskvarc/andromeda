//! A geo-query on a named `GeoProperty` walked by cursor answers its matches in identifier order, past the first page
//! and back.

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
    query::{Locality, builders::SelectorTypeBuilder, geoquery},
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

/// Pins: Query Entities of type Station within the triangle (10,45), (10.1,45), (10,45.1) on geoproperty platform
/// answers, in identifier order, four Stations whose platform lies inside it and a Station whose platform lies far but
/// whose platform instance with a datasetId lies inside; it leaves out a Station whose platform lies far and a Tram
/// whose platform lies inside; walked by cursor from an empty `cursor` two at a time it answers the first two, the next two and the last one,
/// and the previous pages of the last answer the middle two and then the first two
/// Clause: 4.10, 5.5.9.1, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_qry_geo_9111_a_geo_query_on_a_named_geoproperty_walked_by_cursor_answers_its_matches_past_the_first_page_and_back() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let station_type = namespace.entity_type("Station")?;
    let tram_type = namespace.entity_type("Tram")?;
    let platform = namespace.attribute("platform")?;
    let id = |suffix: &str| namespace.urn("Stop", suffix);
    let placed = |suffix: &str, entity_type: &EntityTypeName, place: Shape| -> Result<Entity<Input>> {
        Ok(Entity::builder()
            .id(id(suffix)?)
            .entity_type(entity_type.clone())
            .geo_property(platform.clone(), place)
            .build()?)
    };
    let entities = [
        placed("a-station", &station_type, inside()?)?,
        placed("b-station", &station_type, inside()?)?,
        Entity::builder()
            .id(id("c-dataset")?)
            .entity_type(station_type.clone())
            .geo_property(platform.clone(), far()?)
            .geo_property(
                platform.clone(),
                GeoProperty::builder(inside()?).dataset_id(namespace.dataset_id("Dataset", "survey")?),
            )
            .build()?,
        placed("d-far", &station_type, far()?)?,
        placed("e-tram", &tram_type, inside()?)?,
        placed("f-station", &station_type, inside()?)?,
        placed("g-station", &station_type, inside()?)?,
    ];
    broker.entities().batch_create(entities.as_slice()).send().await?.done()?;
    let matched = ["a-station", "b-station", "c-dataset", "f-station", "g-station"]
        .map(id)
        .into_iter()
        .collect::<Result<Vec<EntityId>, _>>()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let triangle = triangle()?;
    let entities = json.entities();
    let selector = SelectorTypeBuilder::from(&station_type).build()?;
    let within = geoquery::within(triangle.clone()).geoproperty(&platform).build()?;
    let query = || {
        entities
            .query()
            .entity_type(&station_type)
            .geo_q(geoquery::within(triangle.clone()).geoproperty(&platform))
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
