//! Entities whose `GeoProperty` value is written as the clause 4.7.2 string of a geometry, and where each read answers
//! the geometry object that string encodes.
//!
//! The typed model holds a geometry as its shape and reads a string answer as the geometry it encodes, so it cannot
//! tell a string answer from an object one: a geometry string is set on the document as written, and every answer is
//! read as received.

use crate::{
    body_json::json_equals,
    broker::BrokerClient,
    core_string_reads::{CoreString, expect_core_string},
    json_literal_probes::{OBSERVED_AT, Probe},
    json_literal_reads::{Call, Form, Reading, read},
    namespace::Namespace,
    problem::answered,
};
use googletest::{matcher::MatcherResult, prelude::*};
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, operation::CreateEntity},
    model::{Entity, Lossless, RawJson},
};
use sonic_rs::{Value, json};

/// The Polygon the tests write: a `bbox`, a string, an object and an array foreign member, and the `id`
/// `urn:ngsi-ld:Geometry:<namespace>-gate` (IETF RFC 7946 sections 5 and 6.1, clause 4.4).
///
/// # Errors
///
/// Fails when the namespace cannot name the geometry.
pub fn gate(namespace: &Namespace) -> Result<Value> {
    let id = namespace.urn("Geometry", "gate")?;
    Ok(json!({
        "type": "Polygon",
        "coordinates": [[[13.3, 52.4], [13.5, 52.4], [13.5, 52.6], [13.3, 52.6], [13.3, 52.4]]],
        "bbox": [13.3, 52.4, 13.5, 52.6],
        "title": "gate",
        "survey": {"by": "drone"},
        "tags": ["north", "gate"],
        "id": id.to_string()
    }))
}

/// How a geometry is written as a `GeoProperty` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// As the geometry object.
    Object,
    /// As the clause 4.7.2 string of the object.
    Text,
    /// As that string in a value object, `{"@value": <string>}`.
    ValueObject,
}

impl Written {
    /// The value `geometry` is written as.
    #[must_use]
    pub fn value(self, geometry: &Value) -> Value {
        match self {
            Written::Object => geometry.clone(),
            Written::Text => json!(geometry.to_string()),
            Written::ValueObject => json!({"@value": geometry.to_string()}),
        }
    }
}

/// The `GeoProperty` member holding `geometry` written as `written`, observed at the instant every temporal read's
/// window holds.
///
/// # Errors
///
/// Fails when the member is no JSON text.
pub fn geo_member(geometry: &Value, written: Written) -> Result<RawJson> {
    Ok(json!({"type": "GeoProperty", "value": written.value(geometry), "observedAt": OBSERVED_AT})
        .to_string()
        .parse::<RawJson>()?)
}

/// Creates `probe` through `writer`, its `GeoProperty` `attribute` holding `geometry` written as `written`, and records
/// a failure unless the broker answers 201.
///
/// # Errors
///
/// Fails when a member cannot be built or the request cannot be sent.
pub async fn create_with_geometry(writer: &BrokerClient, probe: &Probe, attribute: &str, geometry: &Value, written: Written) -> Result<()> {
    let entity = Entity::builder().id(probe.id.clone()).entity_type(probe.entity_type.clone()).build()?;
    let document = UncheckedDocument::from_entity(&entity, Lossless::Normalized).set_member(attribute, &geo_member(geometry, written)?);
    let request = writer.unchecked(&CreateEntity::builder().entity(&entity).build())?.document(&document);
    expect_that!(
        &writer.send_unchecked(request).await,
        answered(StatusCode::CREATED),
        "Create Entity, {written:?}"
    );
    Ok(())
}

/// Reads `probe` through `client` with Retrieve Entity, Query Entities, Retrieve Temporal Evolution and Query Temporal
/// Evolution in every representation each offers, and records a failure for each answer whose `attribute` does not hold
/// `expected` as its value; `label` names the case in the message.
///
/// # Errors
///
/// Fails when a read does not answer 200.
pub async fn expect_geometry_everywhere(client: &BrokerClient, probe: &Probe, attribute: &str, expected: &Value, label: &str) -> Result<()> {
    expect_core_string(client, probe, CoreString::GeoValue(attribute), expected, label).await
}

/// The `GeoProperty` member holding the JSON string `text` as its value, whatever the text encodes.
///
/// # Errors
///
/// Fails when the member is no JSON text.
pub fn string_member(text: &str) -> Result<RawJson> {
    Ok(json!({"type": "GeoProperty", "value": text}).to_string().parse::<RawJson>()?)
}

/// Reads `probe` through `client` with Retrieve Entity and Query Entities in the normalized, concise and simplified
/// representations, and records a failure for each answer whose `attribute` does not hold `expected` as its value;
/// `label` names the case in the message. The temporal evolution is left out: it holds every instance a write recorded.
///
/// # Errors
///
/// Fails when a read does not answer 200.
pub async fn expect_geometry_in_entity(client: &BrokerClient, probe: &Probe, attribute: &str, expected: &Value, label: &str) -> Result<()> {
    for call in [Call::Retrieve, Call::Query] {
        for form in [Form::Normalized, Form::Concise, Form::KeyValues] {
            let reading = Reading { call, form };
            let Some(path) = CoreString::GeoValue(attribute).path(reading) else {
                continue;
            };
            let body = read(client, probe, reading).await?;
            expect_that!(
                matches!(json_equals(&path, expected.clone()).matches(&body), MatcherResult::Match),
                eq(true),
                "{label}, {reading:?}: {expected} is not at {path} in {}",
                String::from_utf8_lossy(&body)
            );
        }
    }
    Ok(())
}
