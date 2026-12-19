//! Context Source Registrations whose `location`, `observationSpace` and `operationSpace` are written as the clause
//! 4.7.2 string of a geometry, and the answers that hold them, read as received.
//!
//! The registration model writes a geometry as an object and reads a string answer as the geometry it encodes, so it
//! cannot tell a string answer from an object one: each geometry is set on the document as written, and every answer is
//! read as received.

use crate::{
    broker::BrokerClient,
    geometry_strings::{Written, gate},
    namespace::Namespace,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        UncheckedDocument,
        headers::Accept,
        operation::{RegisterContextSource, UpdateRegistration},
    },
    model::{Input, NgsiLdMediaType, RawJson},
    registration::{CSourceRegistration, RegistrationFragment, RegistrationId},
};
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value, json};

/// The members Table 5.2.9-1 types as a geometry, in the order the helpers take their geometries in.
pub const GEOMETRY_MEMBERS: [&str; 3] = ["location", "observationSpace", "operationSpace"];

/// The geometries written near the gate, one for each of [`GEOMETRY_MEMBERS`], each within 13.3 to 13.5 east and 52.4
/// to 52.6 north: the gate Polygon with its `bbox`, foreign members and `id`, a Point with a `bbox` and a number foreign
/// member, and a `LineString` with an `id` (IETF RFC 7946 sections 5 and 6.1, clause 4.4).
///
/// # Errors
///
/// Fails when the namespace cannot name a geometry.
pub fn near_geometries(namespace: &Namespace) -> Result<[Value; 3]> {
    Ok([
        gate(namespace)?,
        json!({"type": "Point", "coordinates": [13.4, 52.5], "bbox": [13.4, 52.5, 13.4, 52.5], "rank": 7}),
        json!({
            "type": "LineString",
            "coordinates": [[13.35, 52.45], [13.45, 52.55]],
            "id": namespace.urn("Geometry", "track")?.to_string()
        }),
    ])
}

/// The geometries written far from the gate, around Madrid, one for each of [`GEOMETRY_MEMBERS`]: a Polygon with a
/// `bbox` and a string foreign member, a Point with an `id`, and a `LineString` with an object foreign member.
///
/// # Errors
///
/// Fails when the namespace cannot name a geometry.
pub fn far_geometries(namespace: &Namespace) -> Result<[Value; 3]> {
    Ok([
        json!({
            "type": "Polygon",
            "coordinates": [[[-3.8, 40.3], [-3.6, 40.3], [-3.6, 40.5], [-3.8, 40.5], [-3.8, 40.3]]],
            "bbox": [-3.8, 40.3, -3.6, 40.5],
            "title": "square"
        }),
        json!({"type": "Point", "coordinates": [-3.7, 40.4], "id": namespace.urn("Geometry", "fountain")?.to_string()}),
        json!({"type": "LineString", "coordinates": [[-3.75, 40.35], [-3.65, 40.45]], "survey": {"by": "foot"}}),
    ])
}

/// `document` with each of [`GEOMETRY_MEMBERS`] holding the geometry of `geometries` in its place, written as
/// `written`.
fn with_geometries(document: UncheckedDocument, geometries: &[Value; 3], written: Written) -> Result<UncheckedDocument> {
    GEOMETRY_MEMBERS.into_iter().zip(geometries).try_fold(document, |document, (member, geometry)| {
        Ok(document.set_member(member, &written.value(geometry).to_string().parse::<RawJson>()?))
    })
}

/// Creates `registration` through `writer` with its geometries `geometries` written as `written`, and records a failure
/// unless the broker answers 201.
///
/// # Errors
///
/// Fails when the document cannot be written or the request cannot be built.
pub async fn register_with_geometries(
    writer: &BrokerClient,
    registration: &CSourceRegistration<Input>,
    geometries: &[Value; 3],
    written: Written,
) -> Result<()> {
    let document = with_geometries(UncheckedDocument::try_from(registration.render())?, geometries, written)?;
    let request = writer
        .unchecked(&RegisterContextSource::builder().registration(registration).build())?
        .document(&document);
    expect_that!(
        &writer.send_unchecked(request).await,
        answered(StatusCode::CREATED),
        "Create Context Source Registration, {written:?}"
    );
    Ok(())
}

/// Updates the registration `id` through `writer`, replacing its geometries by `geometries` written as `written`, and
/// records a failure unless the broker answers 204.
///
/// # Errors
///
/// Fails when the document cannot be written or the request cannot be built.
pub async fn update_geometries(writer: &BrokerClient, id: &RegistrationId, geometries: &[Value; 3], written: Written) -> Result<()> {
    let fragment = RegistrationFragment::builder().build()?;
    let document = with_geometries(UncheckedDocument::try_from(fragment.render())?, geometries, written)?;
    let request = writer
        .unchecked(&UpdateRegistration::builder().id(id).fragment(&fragment).build())?
        .document(&document);
    expect_that!(
        &writer.send_unchecked(request).await,
        answered(StatusCode::NO_CONTENT),
        "Update Context Source Registration, {written:?}"
    );
    Ok(())
}

/// The geometries `answer`, a registration as an answer holds it, holds under [`GEOMETRY_MEMBERS`]; JSON `null` for a
/// member it lacks.
#[must_use]
pub fn geometries_of(answer: &Value) -> [Value; 3] {
    GEOMETRY_MEMBERS.map(|member| answer.get(member).cloned().unwrap_or_default())
}

/// The registration Retrieve Context Source Registration answers for `id` through `reader`, as received.
///
/// # Errors
///
/// Fails when the read does not answer 200 or its body is no JSON.
pub async fn retrieved_registration(reader: &BrokerClient, id: &RegistrationId) -> Result<Value> {
    let received = reader
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(id)
        .send()
        .await?;
    Ok(sonic_rs::from_slice(&received.body)?)
}

/// The registration whose `id` is `id` among `registrations`, an array of registrations as an answer or a notification
/// holds them.
#[must_use]
pub fn registration_with_id<'a>(registrations: &'a Value, id: &RegistrationId) -> Option<&'a Value> {
    registrations
        .as_array()?
        .iter()
        .find(|registration| registration.get("id").and_then(JsonValueTrait::as_str) == Some(id.as_str()))
}
