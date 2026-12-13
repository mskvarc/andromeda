//! A connection closed while idle between two forwarded reads fails neither read.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    connection_counting_relay::{ConnectionCountingRelay, ConnectionEnd},
    entity_matcher::has_attribute,
    eventually::retried,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode, RegistrationStatus},
};
use std::time::Duration;
use tokio::time::sleep;

/// How long the relay keeps a connection that carries no request after an answer.
const RELAY_KEEP_ALIVE: Duration = Duration::from_millis(200);

/// Pins: when the relay before broker B, which an inclusive registration on broker A names, closes the connection of
/// a forwarded Retrieve Entity once it has stayed idle for 200 milliseconds, a second Retrieve Entity a second later
/// reaches B on a new connection, both answer B's speed, and the registration counts two sends and no failure
/// Clause: 4.3.1, 5.7.1.4, Table 5.2.9-2
/// Recorded: Andromeda choice, not v1.9.1: a source may close a persistent connection at any time (RFC 9112 section
/// 9.3.1), and a connection it closed while idle is never the next read's failure
#[gtest]
#[tokio::test]
async fn a_fed_con_7006_a_connection_closed_while_idle_between_two_forwarded_reads_fails_neither_read() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let domain = broker::client(BrokerRole::B)?;
    let relay = ConnectionCountingRelay::start(BrokerRole::B, ConnectionEnd::Idle(RELAY_KEEP_ALIVE))?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let registration_id = namespace.registration_id(1)?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 42)
        .build()?;
    domain.entities().create(&vehicle).send().await?.done()?;
    let registration = CSourceRegistration::builder(relay.endpoint().clone())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id(vehicle_id.clone())])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let first = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&vehicle_id)
        .send()
        .await?;
    expect_that!(first.body(), has_attribute("speed", any_attribute().value(42)));
    // Five times the relay's keep-alive, so the relay has closed the first connection before the second read.
    sleep(RELAY_KEEP_ALIVE * 5).await;
    let second = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&vehicle_id)
        .send()
        .await?;
    expect_that!(second.body(), has_attribute("speed", any_attribute().value(42)));
    let arrivals = relay.arrivals().await;
    let carried: Vec<(usize, Method)> = arrivals.iter().map(|arrival| (arrival.connection, arrival.method.clone())).collect();
    expect_that!(carried, elements_are![eq(&(1, Method::GET)), eq(&(2, Method::GET))]);
    expect_that!(relay.connections(), eq(2));
    retried(async || {
        let registration = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .registrations()
            .retrieve(&registration_id)
            .send()
            .await?;
        verify_that!(registration.output().status, some(eq(RegistrationStatus::Ok)))?;
        verify_that!(registration.output().times_sent, some(eq(2)))?;
        verify_that!(registration.output().times_failed, none())?;
        Ok(())
    })
    .await?;
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
