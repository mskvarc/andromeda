//! Query Entities answers a geometry with its id.

use andromeda_test_suite::{
    attribute_matcher::geo_property,
    broker,
    entity_matcher::has_attribute,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        AttributeName,
        Entity,
        NgsiLdMediaType,
        RawJson,
        geometry::{Geometry, LinearRing, Polygon, Position, Shape},
    },
    query::geoquery,
};

/// Pins: for a Vehicle whose `GeoProperty` location is the Point 1.5, 2.5 written with the member `id` holding a
/// Geometry URN, Query Entities of type Vehicle, and Query Entities of type Vehicle within the square 1, 2 to 2, 3 on
/// location, each answer the Vehicle with location as that Point with that `id`
/// Clause: 4.4, 4.6.4, 4.7.1, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_qry_ent_9019_query_entities_answers_a_geometry_with_its_id() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", "geometry-id")?;
    let geometry_id = namespace.urn("Geometry", "depot")?;
    let depot = Geometry::from(Shape::Point(Position::try_new(1.5, 2.5)?))
        .with_foreign_member("id".parse()?, sonic_rs::to_string(geometry_id.as_str())?.parse::<RawJson>()?);
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .geo_property("location", depot.clone())
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let square = Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(vec![
        Position::try_new(1.0, 2.0)?,
        Position::try_new(2.0, 2.0)?,
        Position::try_new(2.0, 3.0)?,
        Position::try_new(1.0, 3.0)?,
        Position::try_new(1.0, 2.0)?,
    ])?])?);
    let queried = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let by_type = queried.entities().query().entity_type(&vehicle_type).send().await?;
    expect_that!(
        by_type.items(),
        elements_are![all!(has_id(&vehicle_id), has_attribute("location", geo_property().geometry(depot.clone())))]
    );
    let within = queried
        .entities()
        .query()
        .entity_type(&vehicle_type)
        .geo_q(geoquery::within(square).geoproperty(&"location".parse::<AttributeName>()?))
        .send()
        .await?;
    expect_that!(
        within.items(),
        elements_are![all!(has_id(&vehicle_id), has_attribute("location", geo_property().geometry(depot)))]
    );
    Ok(())
}
