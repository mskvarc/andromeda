//! A geometry a context source answers as a JSON string is answered as its object.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    context_source::ContextSource,
    geometry_strings::gate,
    json_literal_probes::Probe,
    json_literal_reads::{Call, Form, Reading, read},
    namespace::Namespace,
    source_answer,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::{
    query::IdPattern,
    registration::{CSourceRegistration, EntityInfo, OperationGroup, RegistrationInfo, RegistrationMode},
};
use sonic_rs::json;

/// Pins: Query Entities over an inclusive registration whose source answers an Entity whose `GeoProperty` holds a
/// Polygon with a `bbox`, foreign members and an `id` written as its clause 4.7.2 string answers 200 with that Polygon
/// as the object, members and `id` included
/// Clause: 4.7.2, 5.7.2, 4.3.6
#[gtest]
#[tokio::test]
async fn n_fed_qry_9032_a_geometry_a_source_answers_as_a_json_string_is_answered_as_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let probe = Probe::numbered(&namespace, 0)?;
    let footprint = namespace.suffixed("footprint");
    let polygon = gate(&namespace)?;
    let registration_id = namespace.registration_id("source")?;
    // The source answers the geometry as a string, which the model reads as the geometry, so the answer is text.
    let answered = json!([{
        "id": probe.id.to_string(),
        "type": probe.entity_type.as_str(),
        footprint.as_str(): {"type": "GeoProperty", "value": polygon.to_string()}
    }]);
    source
        .answer(
            Method::GET,
            "/a/ngsi-ld/v1/entities",
            source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), &answered.to_string()),
        )
        .await?;
    let registration = CSourceRegistration::builder(source.endpoint("a")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(probe.entity_type.clone()).with_id_pattern(format!("urn:ngsi-ld:.+:{namespace}-.*").parse::<IdPattern>()?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([OperationGroup::FederationOps])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let body = read(
        &broker,
        &probe,
        Reading {
            call: Call::Query,
            form: Form::Normalized,
        },
    )
    .await?;
    expect_that!(body, json_equals(&format!("$[0].{footprint}.value"), &polygon));
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
