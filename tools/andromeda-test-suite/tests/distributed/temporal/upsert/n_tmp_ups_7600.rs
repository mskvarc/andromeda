//! A temporal create naming no type is refused before any of it is forwarded.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, problem::problem, recording_relay::RecordingRelay};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, operation::CreateOrUpdateTemporalEvolution},
    model::{ErrorType, Lossless, Property, evolution::TemporalEntity},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: Create or Update Temporal Evolution on broker A of an Entity whose evolution carries `brandName` and speed
/// but no `type`, under an inclusive registration of speed advertising `upsertTemporal` that names broker B behind a
/// relay recording what it receives, answers 400 `BadRequestData`, and the relay receives no request
/// Clause: 5.6.11.4, 5.5.4, 4.5.1
#[gtest]
#[tokio::test]
async fn n_tmp_ups_7600_a_temporal_create_naming_no_type_is_refused_before_any_of_it_is_forwarded() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let relay_b = RecordingRelay::start(BrokerRole::B)?;
    let registration_id = namespace.registration_id(1)?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let registration = CSourceRegistration::builder(relay_b.endpoint().clone())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id(vehicle_id.clone())])
            .property_names(["speed"])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::UpsertTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let vehicle_evolution = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("brandName", Property::builder("Mercedes").observed_at("2021-01-01T00:00:00Z".parse()?))
        .property("speed", Property::builder(42).observed_at("2021-01-01T00:00:00Z".parse()?))
        .build()?;
    // The model gives every evolution a type, so the evolution is written as text without one.
    let document = UncheckedDocument::try_from(vehicle_evolution.render(Lossless::Normalized))?.remove_member("type");
    let request = broker
        .unchecked(&CreateOrUpdateTemporalEvolution::builder().entity(&vehicle_evolution).build())?
        .document(&document);
    let answer = broker.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    expect_that!(relay_b.journal().await, is_empty());
    Ok(())
}
