//! Contains, equals and overlaps on a named `GeoProperty` answer the Entities of their type one of whose instances
//! meets the relation.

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

/// The square of side `side` degrees whose south-west corner is (`west`, `south`).
fn square(west: f64, south: f64, side: f64) -> Result<Shape> {
    Ok(Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(vec![
        Position::try_new(west, south)?,
        Position::try_new(west + side, south)?,
        Position::try_new(west + side, south + side)?,
        Position::try_new(west, south + side)?,
        Position::try_new(west, south)?,
    ])?])?))
}

/// The square (10, 45) to (10.1, 45.1) every query of the test reads against.
fn reference() -> Result<Shape> {
    square(10.0, 45.0, 0.1)
}

/// Pins: among Plots whose footprint is the square (10,45)-(10.1,45.1), a square shifted half its side north-east, a
/// small square inside it, a square far from it, and a footprint far from it whose instance with a datasetId is the
/// square, beside a Shed whose footprint is the square, Query Entities of type Plot on geoproperty footprint answers, in
/// identifier order: for contains of the point (10.03, 45.03) the square, the small square and the datasetId match; for
/// equals of the square the square and the datasetId match; for overlaps of the square the shifted square alone, since
/// an equal or an enclosed polygon does not overlap
/// Clause: 4.10, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_qry_geo_9110_contains_equals_and_overlaps_on_a_named_geoproperty_answer_the_instances_meeting_the_relation() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let plot_type = namespace.entity_type("Plot")?;
    let shed_type = namespace.entity_type("Shed")?;
    let footprint = namespace.attribute("footprint")?;
    let id = |suffix: &str| namespace.urn("Plot", suffix);
    let entities = [
        Entity::builder()
            .id(id("a-square")?)
            .entity_type(plot_type.clone())
            .geo_property(footprint.clone(), reference()?)
            .build()?,
        Entity::builder()
            .id(id("b-shifted")?)
            .entity_type(plot_type.clone())
            .geo_property(footprint.clone(), square(10.05, 45.05, 0.1)?)
            .build()?,
        Entity::builder()
            .id(id("c-inner")?)
            .entity_type(plot_type.clone())
            .geo_property(footprint.clone(), square(10.02, 45.02, 0.02)?)
            .build()?,
        Entity::builder()
            .id(id("d-far")?)
            .entity_type(plot_type.clone())
            .geo_property(footprint.clone(), square(11.0, 46.0, 0.1)?)
            .build()?,
        Entity::builder()
            .id(id("e-dataset")?)
            .entity_type(plot_type.clone())
            .geo_property(footprint.clone(), square(11.0, 46.0, 0.1)?)
            .geo_property(
                footprint.clone(),
                GeoProperty::builder(reference()?).dataset_id(namespace.dataset_id("Dataset", "survey")?),
            )
            .build()?,
        Entity::builder()
            .id(id("f-shed")?)
            .entity_type(shed_type)
            .geo_property(footprint.clone(), reference()?)
            .build()?,
    ];
    broker.entities().batch_create(entities.as_slice()).send().await?.done()?;
    let ids = |suffixes: &[&str]| suffixes.iter().copied().map(id).collect::<Result<Vec<EntityId>, _>>();
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let queried = json.entities();
    let contains = queried
        .query()
        .entity_type(&plot_type)
        .geo_q(geoquery::contains(Shape::Point(Position::try_new(10.03, 45.03)?)).geoproperty(&footprint))
        .send()
        .await?;
    expect_that!(contains.items(), ids_in_order(&ids(&["a-square", "c-inner", "e-dataset"])?));
    let equals = queried
        .query()
        .entity_type(&plot_type)
        .geo_q(geoquery::equals(reference()?).geoproperty(&footprint))
        .send()
        .await?;
    expect_that!(equals.items(), ids_in_order(&ids(&["a-square", "e-dataset"])?));
    let overlaps = queried
        .query()
        .entity_type(&plot_type)
        .geo_q(geoquery::overlaps(reference()?).geoproperty(&footprint))
        .send()
        .await?;
    expect_that!(overlaps.items(), ids_in_order(&ids(&["b-shifted"])?));
    Ok(())
}
