//! A json object, an array of objects and the empty array are stored as written.

use andromeda_test_suite::{
    attribute_matcher::attribute_of,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    problem::answered,
    written_value::written_value,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{AttributeKind, Entity, Lossless, NgsiLdMediaType, RawJson},
};

/// Each `json` written: an object, an array of two objects and the empty array.
const ADMITTED: [&str; 3] = [r#"{"a": 1}"#, r#"[{"a": 1}, {"b": 2}]"#, "[]"];

/// Pins: Create Entity with a `JsonProperty` whose `json` is `{"a": 1}`, `[{"a": 1}, {"b": 2}]` or `[]` answers 201,
/// and Retrieve Entity answers each `json` as written: clause 4.5.24.2 makes `json` "a raw JSON object (or array of
/// objects)", and the empty array is an array of no objects
/// Clause: 4.5.24.2, 4.6.4, 5.6.1.4
#[gtest]
#[tokio::test]
async fn n_ent_cre_9072_a_json_object_an_array_of_objects_and_the_empty_array_are_stored_as_written() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe_type = namespace.entity_type("JsonShapeProbe")?;
    for (index, json) in ADMITTED.into_iter().enumerate() {
        let id = namespace.urn("JsonShapeProbe", index)?;
        let probe = Entity::builder().id(id.clone()).entity_type(probe_type.clone()).build()?;
        // The attribute is written as text so that its `json` reaches the broker exactly as the case states it.
        let tickets: RawJson = format!(r#"{{"type": "JsonProperty", "json": {json}}}"#).parse()?;
        let document = UncheckedDocument::from_entity(&probe, Lossless::Normalized).set_member("tickets", &tickets);
        let request = broker.unchecked(&CreateEntity::builder().entity(&probe).build())?.document(&document);
        expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED), "{json}");
        let retrieved = broker.with_accept(Accept::new(NgsiLdMediaType::Json)).entities().retrieve(&id).send().await?;
        let expected = written_value(json.as_bytes())?;
        expect_that!(
            retrieved.body(),
            has_attribute("tickets", attribute_of(AttributeKind::JsonProperty).json(expected)),
            "{json}"
        );
    }
    Ok(())
}
