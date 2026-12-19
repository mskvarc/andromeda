//! A temporal evolution answers every recorded geometry with its id.

use andromeda_test_suite::{attribute_matcher::geo_property, broker, evolution_matcher::has_evolution, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        EntityFragment,
        NgsiLdMediaType,
        RawJson,
        geometry::{Geometry, Position, Shape},
    },
    query::temporal_query::{self, TemporalProperty},
};

/// Pins: Create Entity whose `GeoProperty` location is the Point 1.5, 2.5 written with the member `id` holding the
/// Geometry URN `depot`, then Update Attributes of location to the Point 3.5, 4.5 written with `id` holding the
/// Geometry URN `yard`, and Retrieve Temporal Evolution of the Entity on `modifiedAt` answers two location instances,
/// each the Point it was written as with its `id`
/// Clause: 4.4, 4.6.4, 4.5.6, 5.7.3
#[gtest]
#[tokio::test]
async fn n_tmp_ret_9075_a_temporal_evolution_answers_every_recorded_geometry_with_its_id() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", "geometry-id")?;
    let identified = |longitude: f64, latitude: f64, name: &str| -> Result<Geometry> {
        let geometry_id = namespace.urn("Geometry", name)?;
        Ok(Geometry::from(Shape::Point(Position::try_new(longitude, latitude)?))
            .with_foreign_member("id".parse()?, sonic_rs::to_string(geometry_id.as_str())?.parse::<RawJson>()?))
    };
    let depot = identified(1.5, 2.5, "depot")?;
    let yard = identified(3.5, 4.5, "yard")?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .geo_property("location", depot.clone())
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let fragment = EntityFragment::builder().geo_property("location", yard.clone()).build()?;
    broker.entities().update_attributes(&vehicle_id, &fragment).send().await?.done()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&vehicle_id)
        .selection(temporal_query::default_range().time_property(TemporalProperty::ModifiedAt))
        .send()
        .await?;
    expect_that!(
        retrieved.body(),
        has_evolution(
            "location",
            all!(len(eq(2)), contains(geo_property().geometry(depot)), contains(geo_property().geometry(yard)))
        )
    );
    Ok(())
}
