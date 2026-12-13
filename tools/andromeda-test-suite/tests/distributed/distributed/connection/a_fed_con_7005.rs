//! A forwarded write that meets a connection the domain broker's side closed is sent once and fails.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    connection_counting_relay::{ConnectionCountingRelay, ConnectionEnd},
    eventually::retried,
    namespace::Namespace,
    problem::answered,
    teardown::AnyAnswer,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: a Create Entity on broker A right after a Retrieve Entity, both under a redirect registration of broker B
/// reached through a relay that counts its connections, goes out on the connection the read left open, and when the
/// relay closes that connection unanswered once it has read the create, the relay reads the create once and accepts
/// no other connection, B never holds the Entity, and the registration counts two sends and one failure
/// Clause: 4.3.1, 4.3.6.3, 5.6.1.4, 5.7.1.4, Table 5.2.9-2
/// Recorded: Andromeda choice, not v1.9.1: a write the source may have carried out before the connection closed is
/// never sent again (RFC 9110 section 9.2.2), so its leg fails
#[gtest]
#[tokio::test]
async fn a_fed_con_7005_a_forwarded_write_that_meets_a_closed_connection_is_sent_once_and_fails() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let domain = broker::client(BrokerRole::B)?;
    let relay = ConnectionCountingRelay::start(BrokerRole::B, ConnectionEnd::OnReuse)?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(relay.endpoint().clone())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id(vehicle_id.clone())])
            .build()?])
        .mode(RegistrationMode::Redirect)
        .operations([DistributedOperation::RetrieveEntity, DistributedOperation::CreateEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let before = broker.with_responses().with_accept(Accept::any()).entities().retrieve(&vehicle_id).send().await;
    expect_that!(&before, answered(StatusCode::NOT_FOUND));
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 56)
        .build()?;
    broker.entities().create(&vehicle).send().await.any_answer();
    let arrivals = relay.arrivals().await;
    let carried: Vec<(usize, Method)> = arrivals.iter().map(|arrival| (arrival.connection, arrival.method.clone())).collect();
    expect_that!(carried, elements_are![eq(&(1, Method::GET)), eq(&(1, Method::POST))]);
    expect_that!(relay.connections(), eq(1));
    let at_domain = domain.with_responses().with_accept(Accept::any()).entities().retrieve(&vehicle_id).send().await;
    expect_that!(&at_domain, answered(StatusCode::NOT_FOUND));
    retried(async || {
        let registration = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .registrations()
            .retrieve(&registration_id)
            .send()
            .await?;
        verify_that!(registration.output().times_sent, some(eq(2)))?;
        verify_that!(registration.output().times_failed, some(eq(1)))?;
        Ok(())
    })
    .await?;
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
