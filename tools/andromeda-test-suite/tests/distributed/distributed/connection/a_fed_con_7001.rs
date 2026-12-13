//! Two forwarded reads to one domain broker travel on one connection.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    connection_counting_relay::{Arrival, ConnectionCountingRelay, ConnectionEnd},
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: two Retrieve Entity requests on broker A, sent one after the other under an inclusive registration of broker
/// B reached through a relay that counts its connections, both answer B's speed and reach B on one connection, neither
/// naming a `Connection` option
/// Clause: 4.3.1, 5.7.1.4, 6.3.19
/// Recorded: Andromeda choice, not v1.9.1: a forwarded read keeps its connection open for the next request to the
/// source (RFC 9112 section 9.3)
#[gtest]
#[tokio::test]
async fn a_fed_con_7001_two_forwarded_reads_to_one_domain_broker_travel_on_one_connection() -> Result<()> {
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
    for _ in 0..2 {
        let retrieved = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&vehicle_id)
            .send()
            .await?;
        expect_that!(retrieved.body(), has_attribute("speed", any_attribute().value(42)));
    }
    let arrivals = relay.arrivals().await;
    let carried: Vec<(usize, Method)> = arrivals.iter().map(|arrival| (arrival.connection, arrival.method.clone())).collect();
    expect_that!(carried, elements_are![eq(&(1, Method::GET)), eq(&(1, Method::GET))]);
    expect_that!(arrivals.iter().map(Arrival::connection_options).collect::<Vec<_>>(), each(is_empty()));
    expect_that!(relay.connections(), eq(1));
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
