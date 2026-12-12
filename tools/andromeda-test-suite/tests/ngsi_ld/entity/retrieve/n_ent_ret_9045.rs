//! A geometry's id reads back in every representation.

use andromeda_test_suite::{
    attribute_matcher::geo_property,
    broker,
    entity_matcher::has_attribute,
    geometry_members::{foreign_member, geo_property_geometry, simplified_geometry},
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::RepresentationSpelling},
    model::{
        AttributeName,
        Entity,
        Lossless,
        NgsiLdMediaType,
        RawJson,
        geometry::{Geometry, Position, Shape},
    },
};

/// Pins: Create Entity whose `GeoProperty` location is the Point 1.5, 2.5 written with the member `id` holding a
/// Geometry URN, and Retrieve Entity answers location as that Point with that `id` and no `@id`, in the normalized,
/// the concise, the simplified and the `GeoJSON` representation
/// Clause: 4.4, 4.6.4, 4.7.1, 4.7.3, 4.5.16.2
/// Recorded: the core @context maps `id` to `@id`, so the geometry's `id` is its node's identifier, which IETF RFC
/// 7946 section 6.1 leaves as a foreign member of the geometry and clause 4.4 answers as `id`
#[gtest]
#[tokio::test]
async fn n_ent_ret_9045_a_geometry_id_reads_back_in_every_representation() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", "geometry-id")?;
    let geometry_id = namespace.urn("Geometry", "depot")?;
    let depot = Geometry::from(Shape::Point(Position::try_new(1.5, 2.5)?))
        .with_foreign_member("id".parse()?, sonic_rs::to_string(geometry_id.as_str())?.parse::<RawJson>()?);
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .geo_property("location", depot.clone())
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let identified = |geometry: Option<&Geometry>, form: &str| {
        expect_that!(geometry, some(eq(&depot)), "{form}");
        expect_that!(
            geometry.and_then(|geometry| foreign_member(geometry, "id")),
            some(eq(&sonic_rs::json!(geometry_id.as_str()))),
            "{form}"
        );
        expect_that!(geometry.and_then(|geometry| foreign_member(geometry, "@id")), none(), "{form}");
    };

    let normalized = json.entities().retrieve(&vehicle_id).send().await?;
    expect_that!(normalized.body(), has_attribute("location", geo_property().geometry(depot.clone())));
    identified(geo_property_geometry(normalized.body(), "location"), "normalized");

    let concise = json
        .entities()
        .retrieve(&vehicle_id)
        .form(Lossless::Concise)
        .spelling(RepresentationSpelling::default().in_options())
        .send()
        .await?;
    identified(geo_property_geometry(concise.body(), "location"), "concise");

    let simplified = json
        .entities()
        .retrieve_simplified(&vehicle_id)
        .spelling(RepresentationSpelling::default().in_options().key_values())
        .send()
        .await?;
    identified(simplified_geometry(simplified.body(), "location"), "simplified");

    let feature = broker
        .with_accept(Accept::new(NgsiLdMediaType::GeoJson))
        .entities()
        .retrieve_geo_json(&vehicle_id)
        .geometry_property(&"location".parse::<AttributeName>()?)
        .send()
        .await?;
    identified(feature.body().geometry.as_ref(), "GeoJSON");
    Ok(())
}
