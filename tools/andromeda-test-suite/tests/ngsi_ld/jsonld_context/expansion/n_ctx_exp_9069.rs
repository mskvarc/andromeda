//! A geometry whose type is written at type is created.

use andromeda_test_suite::{attribute_matcher::geo_property, broker, entity_matcher::has_attribute, namespace::Namespace, problem::answered};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{
        Entity,
        Lossless,
        NgsiLdMediaType,
        RawJson,
        geometry::{BoundingBox, Geometry, Position, Shape},
    },
};

/// Pins: Create Entity under the Core @context alone whose `location` `GeoProperty` and concise `area` `GeoProperty`
/// write their geometry's type as `@type` answers 201, and Retrieve Entity answers both as the `GeoJSON` geometry written,
/// the `bbox` of `area` included, each carrying `type` and no `@type`
/// Clause: 4.4, 4.7.1, 4.7.3, 5.6.1
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9069_a_geometry_whose_type_is_written_at_type_is_created() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .build()?;
    // The model writes a geometry's type as `type` only, so both attributes are written as text.
    let location: RawJson = r#"{"type": "GeoProperty", "value": {"@type": "Point", "coordinates": [1.5, 2.5]}}"#.parse()?;
    let area: RawJson = r#"{"@type": "Point", "coordinates": [3.5, 4.5], "bbox": [3.0, 4.0, 4.0, 5.0]}"#.parse()?;
    let document = UncheckedDocument::from_entity(&vehicle, Lossless::Normalized)
        .set_member("location", &location)
        .set_member("area", &area);
    let request = broker.unchecked(&CreateEntity::builder().entity(&vehicle).build())?.document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    let received = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&vehicle_id)
        .send()
        .await?;
    let expected_location = Geometry::from(Shape::Point(Position::try_new(1.5, 2.5)?));
    let expected_area = Geometry::from(Shape::Point(Position::try_new(3.5, 4.5)?))
        .with_bbox(BoundingBox::try_new(Position::try_new(3.0, 4.0)?, Position::try_new(4.0, 5.0)?)?)?;
    let entity = received.outcome.body();
    expect_that!(entity, has_attribute("location", geo_property().geometry(expected_location)));
    expect_that!(entity, has_attribute("area", geo_property().geometry(expected_area)));
    expect_that!(String::from_utf8_lossy(&received.body), not(contains_substring(r#""@type""#)));
    Ok(())
}
