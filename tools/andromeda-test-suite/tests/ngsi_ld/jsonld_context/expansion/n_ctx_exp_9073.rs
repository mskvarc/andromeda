//! A geometry holding another json ld keyword is refused.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{Entity, ErrorType, Lossless, NgsiLdMediaType, RawJson},
};

/// The detail of the refusal of a geometry holding the keyword `@index`.
const INDEX_KEYWORD: &str = "the request body does not decode: the value at /location/value is refused: invalid 'value' member: the geometry holds the JSON-LD keyword '@index'; a geometry holds GeoJSON members alone, of which 'type' and 'id' may also be written '@type' and '@id'";

/// The detail of the refusal of a geometry holding the keyword `@graph`.
const GRAPH_KEYWORD: &str = "the request body does not decode: the value at /location/value is refused: invalid 'value' member: the geometry holds the JSON-LD keyword '@graph'; a geometry holds GeoJSON members alone, of which 'type' and 'id' may also be written '@type' and '@id'";

/// Pins: Create Entity under the Core @context whose `location` geometry holds `@index` beside its type written
/// `@type`, or `@graph` beside its type written `type`, answers 400 `BadRequestData` naming the keyword, and creates
/// nothing, so reading `@type` as the geometry's type admits no other keyword
/// Clause: 4.7.1, 5.5.4, 5.5.7
///
/// An object holding `@value` is a value object (JSON-LD 1.1 section 9.5) and is read as the clause 4.7.2 string it
/// holds, never as a geometry object, so the keyword written beside `@type` is `@index`.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9073_a_geometry_holding_another_json_ld_keyword_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    for (suffix, value, detail) in [
        ("index", r#"{"@type": "Point", "coordinates": [1.5, 2.5], "@index": "a"}"#, INDEX_KEYWORD),
        ("graph", r#"{"type": "Point", "coordinates": [1.5, 2.5], "@graph": []}"#, GRAPH_KEYWORD),
    ] {
        let id = namespace.urn("Vehicle", suffix)?;
        let vehicle = Entity::builder().id(id.clone()).entity_type(vehicle_type.clone()).build()?;
        // The model holds a geometry as a geometry, so a geometry holding a keyword is written as text.
        let location: RawJson = format!(r#"{{"type": "GeoProperty", "value": {value}}}"#).parse()?;
        let document = UncheckedDocument::from_entity(&vehicle, Lossless::Normalized).set_member("location", &location);
        let request = broker.unchecked(&CreateEntity::builder().entity(&vehicle).build())?.document(&document);
        expect_that!(
            &broker.send_unchecked(request).await,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(detail),
            "{value}"
        );
        let missing = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&id)
            .send()
            .await;
        expect_that!(&missing, answered(StatusCode::NOT_FOUND), "{value}");
    }
    Ok(())
}
