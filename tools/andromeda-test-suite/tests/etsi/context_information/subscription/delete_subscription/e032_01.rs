//! A delete whose target names no subscription, or is not a valid URI, is refused (clause 5.8.5).

use crate::unchecked_requests::{refused, refused_method};
use andromeda_test_suite::{broker, wire::request_to};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::model::ErrorType;

/// Pins: Check that one cannot delete a subscription: If the subscription Id is not present or it is not a valid URI,
/// then an error shall be raised
/// Clause: 5.8.5
/// Expected: an empty id sends the request to the collection `subscriptions/`, which serves GET and POST only
/// (clause 6.10.3), so the 405 carries an Allow header naming both and not DELETE (clause 6.3.2)
#[gtest]
#[tokio::test]
async fn e032_01_01_not_present_id() -> Result<()> {
    let broker = broker::front()?;
    let collection = "subscriptions/";
    refused_method(&broker, request_to(&broker, Method::DELETE, collection)?, collection).await
}

/// Pins: Check that one cannot delete a subscription: If the subscription Id is not present or it is not a valid URI,
/// then an error shall be raised
/// Clause: 5.8.5
#[gtest]
#[tokio::test]
async fn e032_01_02_invalid_id() -> Result<()> {
    let broker = broker::front()?;
    let request = request_to(&broker, Method::DELETE, "subscriptions/InvalidUri")?;
    refused(&broker, request, ErrorType::BadRequestData).await
}
