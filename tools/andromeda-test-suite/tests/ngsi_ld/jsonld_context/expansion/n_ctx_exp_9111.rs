//! A geometry string held for the JSON-LD processor is stored as its object with its members.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    core_context::under_inline_context,
    geometry_strings::gate,
    json_literal_probes::Probe,
    json_literal_reads::{Call, Form, Reading, read},
    namespace::Namespace,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, operation::CreateEntity},
    model::{Entity, Lossless, RawJson},
};
use sonic_rs::json;

/// Pins: Create Entity under a body @context that redefines `value` as `v` typed `@id`, writing a `GeoProperty` value
/// under `v` as the clause 4.7.2 string of a Polygon with a `bbox`, foreign members and an `id`, and under one that
/// redefines `location` as `loc` typed `@id`, writing `loc` as a `GeoProperty` whose value is the string of a Point,
/// answers 201 for each, and Retrieve Entity in the normalized representation under the Core @context answers each
/// geometry as the object written, members and `id` included
/// Clause: 4.7.2, 5.5.7, JSON-LD 1.1 section 4.2.2
///
/// A member written under a term that redefines its core term is held as written and expanded by the JSON-LD
/// processor; a geometry string there is read before the processor runs, so it expands as the object.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9111_a_geometry_string_held_for_the_json_ld_processor_is_stored_as_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let redefined_value = under_inline_context(&broker, r#"{"v": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@type": "@id"}}"#)?;
    let redefined_location = under_inline_context(&broker, r#"{"loc": {"@id": "https://uri.etsi.org/ngsi-ld/location", "@type": "@id"}}"#)?;
    let footprint = namespace.suffixed("footprint");
    let polygon = gate(&namespace)?;
    let point = json!({"type": "Point", "coordinates": [1.5, 2.5]});
    let raw = |member: sonic_rs::Value| member.to_string().parse::<RawJson>();
    let cases = [
        (
            &redefined_value,
            footprint.as_str(),
            raw(json!({"type": "GeoProperty", "v": polygon.to_string()}))?,
            footprint.as_str(),
            &polygon,
        ),
        (
            &redefined_location,
            "loc",
            raw(json!({"type": "GeoProperty", "value": point.to_string()}))?,
            "location",
            &point,
        ),
    ];
    for (index, (writer, written_name, member, stored_name, expected)) in cases.iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        let entity = Entity::builder().id(probe.id.clone()).entity_type(probe.entity_type.clone()).build()?;
        let document = UncheckedDocument::from_entity(&entity, Lossless::Normalized).set_member(written_name, member);
        let request = writer.unchecked(&CreateEntity::builder().entity(&entity).build())?.document(&document);
        expect_that!(&writer.send_unchecked(request).await, answered(StatusCode::CREATED), "{written_name}");
        let body = read(
            &broker,
            &probe,
            Reading {
                call: Call::Retrieve,
                form: Form::Normalized,
            },
        )
        .await?;
        expect_that!(body, json_equals(&format!("$.{stored_name}.value"), *expected), "{written_name}");
    }
    Ok(())
}
