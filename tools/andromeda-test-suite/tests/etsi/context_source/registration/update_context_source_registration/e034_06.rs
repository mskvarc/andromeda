//! An update of a context source registration whose target names no id is refused with 405 (clause 5.9.3).

use crate::{
    entity_operations::ld_json_body_client,
    geometry_payloads::polygon,
    registration_operations::{csource_endpoint, update_registration_request},
    registration_payloads::{VEHICLE_PARKING_TERMS, a456_information, parking_information},
    unchecked_requests::refused_method,
};
use andromeda_test_suite::{broker, cleanup::Cleanup, namespace::Namespace, problem::answered, vocabulary::Vocabulary, wire::api_uri};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::UncheckedDocument,
    registration::{CSourceRegistration, RegistrationId},
};

/// Pins: Check that one cannot update a context source registration under some conditions
/// Clause: 5.9.3
/// Isolation: each idPattern is prefixed with the test's namespace (`urn:ngsi-ld:OffStreetParking:<ns>-`), so it
/// matches only the test's own entities
/// Expected: an empty id sends the request to the collection `csourceRegistrations/`, which serves GET and POST only
/// (clause 6.8.3), so the 405 carries an Allow header naming both and not PATCH (clause 6.3.2)
#[gtest]
#[tokio::test]
async fn e034_06_01_update_a_context_source_registration_by_id_if_the_id_is_not_present() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vocabulary = Vocabulary::register(&broker, &namespace, &VEHICLE_PARKING_TERMS).await?;
    let writer = ld_json_body_client(&broker, &vocabulary)?;
    let endpoint = csource_endpoint(&namespace, "my.csource.org:1026").await?;
    let registration = CSourceRegistration::builder(endpoint.as_str())
        .id(namespace.urn_text("ContextSourceRegistration", 1).parse::<RegistrationId>()?)
        .information([a456_information(namespace.urn("Vehicle", "A456")?)?, parking_information(&namespace)?])
        .build()?;
    let id = registration.id().or_fail()?;
    let _registration = Cleanup::of(&writer).registration_of(&registration);
    writer.registrations().register(&registration).send().await?;

    // The body is a located registration of type `building` with an empty id, which no typed value writes.
    let located = CSourceRegistration::builder(endpoint.as_str())
        .information([a456_information(namespace.urn("Vehicle", "A456")?)?, parking_information(&namespace)?])
        .location(polygon(&[(100.0, 0.0), (101.0, 0.0), (101.0, 1.0), (100.0, 1.0), (100.0, 0.0)])?)
        .build()?;
    let document = UncheckedDocument::try_from(located.render())?.set_text("id", "").set_text("type", "building");
    let collection = "csourceRegistrations/";
    let request = update_registration_request(&writer, id, &document)?.uri(api_uri(&writer, collection)?);
    refused_method(&writer, request, collection).await?;

    let deleted = broker.with_responses().registrations().delete(id).send().await;
    verify_that!(&deleted, answered(StatusCode::NO_CONTENT))
}
