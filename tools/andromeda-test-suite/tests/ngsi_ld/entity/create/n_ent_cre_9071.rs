//! A json that is no object and no array of objects is bad request data.

use andromeda_test_suite::{broker, namespace::Namespace, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{Entity, ErrorType, Lossless, NgsiLdMediaType, RawJson},
};

/// Each `json` written: an array of numbers, a number, a string, an array mixing an object and a string, and an array
/// holding an array of objects.
const REFUSED: [&str; 5] = ["[1, 2]", "1", r#""text""#, r#"[{"a": 1}, "b"]"#, r#"[[{"a": 1}]]"#];

/// Pins: Create Entity with a `JsonProperty` whose `json` is `[1, 2]`, `1`, `"text"`, `[{"a": 1}, "b"]` or
/// `[[{"a": 1}]]` answers 400 `BadRequestData`, and Retrieve Entity of each answers 404 `ResourceNotFound`: clause
/// 4.5.24.2 makes `json` "a raw JSON object (or array of objects)"
/// Clause: 4.5.24.2, 5.5.4, 5.6.1.4
#[gtest]
#[tokio::test]
async fn n_ent_cre_9071_a_json_that_is_no_object_and_no_array_of_objects_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe_type = namespace.entity_type("JsonShapeProbe")?;
    for (index, json) in REFUSED.into_iter().enumerate() {
        let id = namespace.urn("JsonShapeProbe", index)?;
        let probe = Entity::builder().id(id.clone()).entity_type(probe_type.clone()).build()?;
        // The attribute is written as text so that its `json` reaches the broker exactly as the case states it.
        let tickets: RawJson = format!(r#"{{"type": "JsonProperty", "json": {json}}}"#).parse()?;
        let document = UncheckedDocument::from_entity(&probe, Lossless::Normalized).set_member("tickets", &tickets);
        let request = broker.unchecked(&CreateEntity::builder().entity(&probe).build())?.document(&document);
        let answer = broker.send_unchecked(request).await;
        expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData), "{json}");
        let retrieved = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&id)
            .send()
            .await;
        expect_that!(&retrieved, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound), "{json}");
    }
    Ok(())
}
