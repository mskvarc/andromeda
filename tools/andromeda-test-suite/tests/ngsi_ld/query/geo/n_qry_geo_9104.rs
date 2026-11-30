//! A typed geo-query past three hundred far Entities of its types answers what its types hold inside, in identifier
//! order.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        EntityId,
        EntityTypeName,
        GeoProperty,
        Input,
        NgsiLdMediaType,
        geometry::{LinearRing, Polygon, Position, Shape},
    },
    query::{geoquery, type_selection},
};

/// How many Stations located far from the triangle sort after the first Station inside it and before every other
/// Entity of the test, more than the geo page's short walk visits.
const FAR_STATIONS: u32 = 300;

/// How many Entities one Batch Create carries.
const BATCH: usize = 100;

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

/// A point inside the triangle's bounding box and outside the triangle.
fn in_its_box() -> Result<Shape> {
    Ok(Shape::Point(Position::try_new(10.08, 45.08)?))
}

/// A point far from the triangle and its bounding box.
fn far() -> Result<Shape> {
    Ok(Shape::Point(Position::try_new(11.0, 46.0)?))
}

/// Pins: beside 300 Stations located far from the triangle (10,45), (10.1,45), (10,45.1), which sort after one Station
/// inside it and before every other Entity of the test in identifier order, Query Entities of type Station|Kiosk within
/// the triangle answers, in identifier order, that Station, a Station and a Kiosk inside it, an Entity typed both Tram
/// and Station inside it, and a Station located far whose location instance with a datasetId lies inside; it leaves
/// out a Tram inside the triangle, a Station whose location inside it has expired, and a Station inside the triangle's
/// bounding box but outside the triangle; paged two at a time it answers the same Entities in the same order. Query
/// Entities of type Station within the triangle on geoproperty area answers, in identifier order, a Station whose area
/// lies inside and a Station whose area lies far but whose area instance with a datasetId lies inside, and leaves out
/// a Tram whose area lies inside and a Station whose area lies in the bounding box outside the triangle
/// Clause: 4.10, 4.17, 4.22, 5.5.9, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_qry_geo_9104_a_typed_geo_query_past_three_hundred_far_entities_of_its_types_answers_what_its_types_hold_inside_in_identifier_order() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let station_type = namespace.entity_type("Station")?;
    let kiosk_type = namespace.entity_type("Kiosk")?;
    let tram_type = namespace.entity_type("Tram")?;
    let area = namespace.attribute("area")?;
    let id = |suffix: &str| namespace.urn("Site", suffix);
    let located = |suffix: &str, entity_type: &EntityTypeName, location: Shape| -> Result<Entity<Input>> {
        Ok(Entity::builder()
            .id(id(suffix)?)
            .entity_type(entity_type.clone())
            .geo_property("location", location)
            .build()?)
    };
    let mut entities = vec![located("0-early", &station_type, inside()?)?];
    for index in 0..FAR_STATIONS {
        entities.push(located(&format!("a-far-{index:03}"), &station_type, far()?)?);
    }
    entities.extend([
        located("b-station", &station_type, inside()?)?,
        located("c-kiosk", &kiosk_type, inside()?)?,
        Entity::builder()
            .id(id("d-both")?)
            .entity_type(vec![tram_type.clone(), station_type.clone()])
            .geo_property("location", inside()?)
            .build()?,
        located("e-tram", &tram_type, inside()?)?,
        Entity::builder()
            .id(id("f-dataset")?)
            .entity_type(station_type.clone())
            .geo_property("location", far()?)
            .geo_property("location", GeoProperty::builder(inside()?).dataset_id(namespace.dataset_id("Dataset", "gps")?))
            .build()?,
        Entity::builder()
            .id(id("g-expired")?)
            .entity_type(station_type.clone())
            .geo_property("location", GeoProperty::builder(inside()?).expires_at("2000-01-01T00:00:00Z".parse()?))
            .build()?,
        located("h-in-its-box", &station_type, in_its_box()?)?,
        Entity::builder()
            .id(id("j-area")?)
            .entity_type(station_type.clone())
            .geo_property(area.clone(), inside()?)
            .build()?,
        Entity::builder()
            .id(id("k-area-tram")?)
            .entity_type(tram_type.clone())
            .geo_property(area.clone(), inside()?)
            .build()?,
        Entity::builder()
            .id(id("l-area-in-its-box")?)
            .entity_type(station_type.clone())
            .geo_property(area.clone(), in_its_box()?)
            .build()?,
        Entity::builder()
            .id(id("m-area-dataset")?)
            .entity_type(station_type.clone())
            .geo_property(area.clone(), far()?)
            .geo_property(
                area.clone(),
                GeoProperty::builder(inside()?).dataset_id(namespace.dataset_id("Dataset", "survey")?),
            )
            .build()?,
    ]);
    for batch in entities.chunks(BATCH) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let located_inside = ["0-early", "b-station", "c-kiosk", "d-both", "f-dataset"]
        .map(id)
        .into_iter()
        .collect::<Result<Vec<EntityId>, _>>()?;
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(type_selection::entity_type(&station_type).or(&kiosk_type))
        .geo_q(geoquery::within(triangle()?))
        .limit(20)
        .send()
        .await?;
    expect_that!(page.items(), ids_in_order(&located_inside));
    for (offset, expected) in [0, 2, 4].into_iter().zip(located_inside.chunks(2)) {
        let paged = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .entity_type(type_selection::entity_type(&station_type).or(&kiosk_type))
            .geo_q(geoquery::within(triangle()?))
            .limit(2)
            .offset(offset)
            .send()
            .await?;
        expect_that!(paged.items(), ids_in_order(expected));
    }
    let area_inside = ["j-area", "m-area-dataset"].map(id).into_iter().collect::<Result<Vec<EntityId>, _>>()?;
    let by_area = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&station_type)
        .geo_q(geoquery::within(triangle()?).geoproperty(&area))
        .limit(20)
        .send()
        .await?;
    expect_that!(by_area.items(), ids_in_order(&area_inside));
    Ok(())
}
