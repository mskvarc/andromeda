//! The reads two HEAD requests forward to one domain broker travel on one connection.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    connection_counting_relay::{Arrival, ConnectionCountingRelay, ConnectionEnd},
    namespace::Namespace,
    outcome::Done,
    raw_call::call,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::Entity,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: two HEAD requests of Retrieve Entity on broker A, sent one after the other under an inclusive registration of
/// broker B reached through a relay that counts its connections, each answer 200 without a body and forward the GET of
/// their resource, and both GETs reach B on one connection, neither naming a `Connection` option
/// Clause: 4.3.1, 5.7.1.4, 6.3.19
/// Recorded: Andromeda choice, not v1.9.1: a HEAD request is answered by the GET of its resource (RFC 9110 section
/// 9.3.2), so what it forwards is that GET, which keeps its connection open for the next request to the source (RFC
/// 9112 section 9.3)
#[gtest]
#[tokio::test]
async fn a_fed_con_7002_the_reads_two_head_requests_forward_to_one_domain_broker_travel_on_one_connection() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let domain = broker::client(BrokerRole::B)?;
    let relay = ConnectionCountingRelay::start(BrokerRole::B, ConnectionEnd::Kept)?;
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
    let target = format!("entities/{vehicle_id}");
    for _ in 0..2 {
        let answer = call(&broker, Method::HEAD, &target, &[("Accept", "application/json")], None).await?;
        expect_that!(answer.status(), eq(StatusCode::OK));
        expect_that!(answer.body().as_ref(), is_empty());
    }
    let arrivals = relay.arrivals().await;
    let carried: Vec<(usize, Method)> = arrivals.iter().map(|arrival| (arrival.connection, arrival.method.clone())).collect();
    expect_that!(carried, elements_are![eq(&(1, Method::GET)), eq(&(1, Method::GET))]);
    expect_that!(arrivals.iter().map(Arrival::connection_options).collect::<Vec<_>>(), each(is_empty()));
    expect_that!(relay.connections(), eq(1));
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
