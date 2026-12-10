//! A temporal representation of an entity is not deleted by a request without an entity id, nor by one whose id the
//! broker refuses (clause 5.6.16).

use crate::unchecked_requests::{refused, refused_method};
use andromeda_test_suite::{broker, wire::request_to};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::model::ErrorType;

/// Pins: Check that an error is raised if one deletes a temporal entity with an empty/invalid `EntityId`
/// Clause: 5.6.16
/// Vocabulary: none (the test references no @context)
/// Expected: an empty id sends the request to the collection `temporal/entities/`, which serves GET and POST only
/// (clause 6.18.3), so the 405 carries an Allow header naming both and not DELETE (clause 6.3.2)
#[gtest]
#[tokio::test]
async fn e009_02_01_delete_a_temporal_representation_of_an_entity_with_an_empty_entity_id() -> Result<()> {
    let broker = broker::front()?;
    let collection = "temporal/entities/";
    refused_method(&broker, request_to(&broker, Method::DELETE, collection)?, collection).await
}

/// Pins: Check that an error is raised if one deletes a temporal entity with an empty/invalid `EntityId`
/// Clause: 5.6.16
/// Vocabulary: none (the test references no @context)
#[gtest]
#[tokio::test]
async fn e009_02_02_delete_a_temporal_representation_of_an_entity_with_an_invalid_entity_id() -> Result<()> {
    let broker = broker::front()?;
    refused(
        &broker,
        request_to(&broker, Method::DELETE, "temporal/entities/invalidId")?,
        ErrorType::BadRequestData,
    )
    .await
}
