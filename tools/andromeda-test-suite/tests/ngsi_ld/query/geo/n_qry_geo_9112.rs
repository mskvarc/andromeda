//! A geo-query on `location` and one on a named `GeoProperty` each answer the Entities holding an instance at the place,
//! whichever of the two an Entity holds there.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        EntityId,
        GeoProperty,
        NgsiLdMediaType,
        geometry::{LinearRing, Polygon, Position, Shape},
    },
    query::geoquery,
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

/// Pins: among Depots, one holding `location` and `platform` both inside the triangle (10,45), (10.1,45), (10,45.1),
/// one holding `location` inside alone, one holding `platform` inside alone, one holding both far, and one whose
/// default `location` is far beside a `location` instance with a datasetId inside, Query Entities of type Depot
/// within the triangle answers, in identifier order, the first, the second and the last on `location`, and the first and
/// the third on `platform`
/// Clause: 4.5.16.1, 4.10, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_qry_geo_9112_a_custom_geoproperty_and_location_at_one_place_are_both_found() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let depot_type = namespace.entity_type("Depot")?;
    let platform = namespace.attribute("platform")?;
    let id = |suffix: &str| namespace.urn("Depot", suffix);
    let entities = [
        Entity::builder()
            .id(id("a-both")?)
            .entity_type(depot_type.clone())
            .geo_property("location", inside()?)
            .geo_property(platform.clone(), inside()?)
            .build()?,
        Entity::builder()
            .id(id("b-location")?)
            .entity_type(depot_type.clone())
            .geo_property("location", inside()?)
            .build()?,
        Entity::builder()
            .id(id("c-platform")?)
            .entity_type(depot_type.clone())
            .geo_property(platform.clone(), inside()?)
            .build()?,
        Entity::builder()
            .id(id("d-far")?)
            .entity_type(depot_type.clone())
            .geo_property("location", far()?)
            .geo_property(platform.clone(), far()?)
            .build()?,
        Entity::builder()
            .id(id("e-dataset")?)
            .entity_type(depot_type.clone())
            .geo_property("location", far()?)
            .geo_property(
                "location",
                GeoProperty::builder(inside()?).dataset_id(namespace.dataset_id("Dataset", "survey")?),
            )
            .build()?,
    ];
    broker.entities().batch_create(entities.as_slice()).send().await?.done()?;
    let ids = |suffixes: &[&str]| suffixes.iter().copied().map(id).collect::<Result<Vec<EntityId>, _>>();
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let queried = json.entities();

    let on_location = queried.query().entity_type(&depot_type).geo_q(geoquery::within(triangle()?)).send().await?;
    expect_that!(on_location.items(), ids_in_order(&ids(&["a-both", "b-location", "e-dataset"])?));
    let on_platform = queried
        .query()
        .entity_type(&depot_type)
        .geo_q(geoquery::within(triangle()?).geoproperty(&platform))
        .send()
        .await?;
    expect_that!(on_platform.items(), ids_in_order(&ids(&["a-both", "c-platform"])?));
    Ok(())
}
