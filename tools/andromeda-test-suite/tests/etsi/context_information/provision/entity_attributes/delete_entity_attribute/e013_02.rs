//! An attribute is not deleted when its entity id is absent or not a URI, or when its attribute name is absent (clause
//! 5.6.5).

use crate::{
    entity_operations::delete_entities,
    unchecked_requests::{answered_with, refused_method},
    vehicle_entity_payloads::VEHICLE_BRAND_PARKED_SPEED_SOURCE_TERMS,
    vehicle_fixtures::create_vehicle_brand_parked_speed_gps,
};
use andromeda_test_suite::{
    broker::{self, BrokerClient},
    namespace::Namespace,
    wire::{content_type, request_to},
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{http::UncheckedRequest, model::APPLICATION_JSON};

/// A `DELETE` of `target`, written exactly as given and sent as `application/json` without a `Link`.
fn delete_request(broker: &BrokerClient, target: &str) -> Result<UncheckedRequest> {
    // Each path leaves out the entity id or the attribute name, or names an id the model refuses, so no typed Delete
    // Attribute writes it.
    Ok(content_type(request_to(broker, Method::DELETE, target)?, &APPLICATION_JSON)?)
}

/// The [`delete_request`] of `target`, requiring `status`.
async fn refused_delete(broker: &BrokerClient, target: &str, status: StatusCode) -> Result<()> {
    answered_with(broker, delete_request(broker, target)?, status).await
}

/// Pins: Check that one cannot delete an attribute from an entity with invalid/missing ids
/// Clause: 5.6.5
#[gtest]
#[tokio::test]
async fn e013_02_01_delete_an_attribute_if_the_entity_id_is_not_present() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    create_vehicle_brand_parked_speed_gps(&broker, &namespace, &VEHICLE_BRAND_PARKED_SPEED_SOURCE_TERMS).await?;
    let id = namespace.urn("Vehicle", 1)?;

    refused_delete(&broker, "entities//attrs/speed?deleteAll=false", StatusCode::BAD_REQUEST).await?;

    delete_entities(&broker, &[&id]).await;
    Ok(())
}

/// Pins: Check that one cannot delete an attribute from an entity with invalid/missing ids
/// Clause: 5.6.5
#[gtest]
#[tokio::test]
async fn e013_02_02_delete_an_attribute_if_the_entity_id_is_not_a_valid_uri() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    create_vehicle_brand_parked_speed_gps(&broker, &namespace, &VEHICLE_BRAND_PARKED_SPEED_SOURCE_TERMS).await?;
    let id = namespace.urn("Vehicle", 1)?;

    refused_delete(&broker, "entities/thisIsAnInvalidURI/attrs/speed?deleteAll=false", StatusCode::BAD_REQUEST).await?;

    delete_entities(&broker, &[&id]).await;
    Ok(())
}

/// Pins: Check that one cannot delete an attribute from an entity with invalid/missing ids
/// Clause: 5.6.5
/// Expected: the attributes path without a name serves POST and PATCH only (clause 6.6.3), so the 405 carries an
/// Allow header naming both and not DELETE (clause 6.3.2)
#[gtest]
#[tokio::test]
async fn e013_02_03_delete_an_attribute_if_the_attribute_name_is_not_present() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    create_vehicle_brand_parked_speed_gps(&broker, &namespace, &VEHICLE_BRAND_PARKED_SPEED_SOURCE_TERMS).await?;
    let id = namespace.urn("Vehicle", 1)?;

    let target = format!("entities/{id}/attrs/?deleteAll=false");
    refused_method(&broker, delete_request(&broker, &target)?, &target).await?;

    delete_entities(&broker, &[&id]).await;
    Ok(())
}
