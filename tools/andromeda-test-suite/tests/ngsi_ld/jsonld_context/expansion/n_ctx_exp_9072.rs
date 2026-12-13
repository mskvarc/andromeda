//! A geometry given as a json string is read as geojson and not through the context.

use andromeda_test_suite::{
    attribute_matcher::geo_property,
    body_json::json_equals,
    broker::{self, BrokerClient},
    core_context::under_inline_context,
    entity_matcher::has_attribute,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        UncheckedDocument,
        UncheckedRequest,
        headers::Accept,
        operation::{CreateEntity, RetrieveEntity},
    },
    model::{
        Entity,
        EntityId,
        EntityTypeName,
        ErrorType,
        Lossless,
        NgsiLdMediaType,
        RawJson,
        geometry::{Geometry, Position, Shape},
    },
};

/// The detail of the refusal of a string whose text names no `type`.
const NO_STRING_TYPE: &str =
    "the request body does not decode: the value at /location/value is refused: invalid 'value' member: a GeoJSON geometry must carry a string `type`";

/// The clause 4.7.2 string whose type is written `type`.
const STRING_TYPE: &str = r#""{\"type\": \"Point\", \"coordinates\": [1.5, 2.5]}""#;

/// The clause 4.7.2 string whose type is written `@type`.
const STRING_AT_TYPE: &str = r#""{\"@type\": \"Point\", \"coordinates\": [1.5, 2.5]}""#;

/// The clause 4.7.2 string whose type is written `tps`, a term the body @context aliases to `@type`.
const STRING_TPS: &str = r#""{\"tps\": \"Point\", \"coordinates\": [1.5, 2.5]}""#;

/// Create Entity of the Vehicle `id` through `writer`, its `location` holding `string` as the value.
fn create_request(writer: &BrokerClient, id: &EntityId, vehicle_type: &EntityTypeName, string: &str) -> Result<UncheckedRequest> {
    let vehicle = Entity::builder().id(id.clone()).entity_type(vehicle_type.clone()).build()?;
    // The model holds a geometry as a geometry, so the string form of clause 4.7.2 is written as text.
    let location: RawJson = format!(r#"{{"type": "GeoProperty", "value": {string}}}"#).parse()?;
    let document = UncheckedDocument::from_entity(&vehicle, Lossless::Normalized).set_member("location", &location);
    Ok(writer.unchecked(&CreateEntity::builder().entity(&vehicle).build())?.document(&document))
}

/// Pins: Create Entity with a `location` whose value is the clause 4.7.2 string `{"type": "Point", ...}` answers 201
/// and reads back as that Point object, never as the string, while the string `{"@type": "Point", ...}`, and the string `{"tps": "Point", ...}`
/// under a body @context aliasing `@type` as `tps`, each answer 400 `BadRequestData` with a detail saying the geometry
/// carries no string `type`, and create nothing
/// Clause: 4.7.2, 5.5.4, 5.6.1
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9072_a_geometry_given_as_a_json_string_is_read_as_geojson_and_not_through_the_context() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let aliasing = under_inline_context(&broker, r#"{"tps": "@type"}"#)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let read_id = namespace.urn("Vehicle", "read")?;
    let request = create_request(&broker, &read_id, &vehicle_type, STRING_TYPE)?;
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&read_id)
        .send()
        .await?;
    let expected = Geometry::from(Shape::Point(Position::try_new(1.5, 2.5)?));
    expect_that!(retrieved.body(), has_attribute("location", geo_property().geometry(expected)));
    // The typed model reads a string answer as the geometry it encodes, so the answer is read as received too.
    let received = broker
        .send_unchecked(broker.unchecked(&RetrieveEntity::builder().id(&read_id).format(Lossless::Normalized).build())?)
        .await?
        .into_body();
    expect_that!(
        received,
        json_equals("$.location.value", sonic_rs::json!({"type": "Point", "coordinates": [1.5, 2.5]}))
    );
    for (suffix, writer, string) in [("at-type", &broker, STRING_AT_TYPE), ("alias", &aliasing, STRING_TPS)] {
        let id = namespace.urn("Vehicle", suffix)?;
        let request = create_request(writer, &id, &vehicle_type, string)?;
        expect_that!(
            &writer.send_unchecked(request).await,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(NO_STRING_TYPE),
            "{string}"
        );
        let missing = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&id)
            .send()
            .await;
        expect_that!(&missing, answered(StatusCode::NOT_FOUND), "{string}");
    }
    Ok(())
}
