//! A registration neither sets nor removes the connection option of a request forwarded to a domain broker.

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

/// Pins: two Retrieve Entity requests on broker A under an inclusive registration of broker B whose
/// `contextSourceInfo` sets `Connection` to `close` reach B on one connection naming no `Connection` option, and a
/// Create Entity on A under a redirect registration of broker C whose `contextSourceInfo` sets `Connection` to
/// `keep-alive` takes effect on C and names the option `close` alone, each domain reached through a relay that counts
/// its connections
/// Clause: 4.3.1, 4.3.6.5, 6.3.19
/// Recorded: clause 4.3.6.5 has a broker ignore the binding-specific headers `contextSourceInfo` names; Andromeda
/// decides the `Connection` option of a forwarded request by its method alone
#[gtest]
#[tokio::test]
async fn a_fed_con_7004_a_registration_neither_sets_nor_removes_the_connection_option_of_a_forwarded_request() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let read_domain = broker::client(BrokerRole::B)?;
    let written_domain = broker::client(BrokerRole::C)?;
    let read_relay = ConnectionCountingRelay::start(BrokerRole::B, ConnectionEnd::Kept)?;
    let written_relay = ConnectionCountingRelay::start(BrokerRole::C, ConnectionEnd::Kept)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let read_vehicle_id = namespace.urn("Vehicle", "read")?;
    let written_vehicle_id = namespace.urn("Vehicle", "written")?;
    let read_registration_id = namespace.registration_id("read")?;
    let written_registration_id = namespace.registration_id("written")?;
    let read_vehicle = Entity::builder()
        .id(read_vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 42)
        .build()?;
    read_domain.entities().create(&read_vehicle).send().await?.done()?;
    let read_registration = CSourceRegistration::builder(read_relay.endpoint().clone())
        .id(read_registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id(read_vehicle_id.clone())])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity])
        .context_source_info(("Connection", "close"))
        .build()?;
    let written_registration = CSourceRegistration::builder(written_relay.endpoint().clone())
        .id(written_registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id(written_vehicle_id.clone())])
            .build()?])
        .mode(RegistrationMode::Redirect)
        .operations([DistributedOperation::CreateEntity])
        .context_source_info(("Connection", "keep-alive"))
        .build()?;
    broker.registrations().register(&read_registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _read_registration_cleanup = Cleanup::of(&broker).registration(&read_registration_id);
    broker.registrations().register(&written_registration).send().await?;
    let _written_registration_cleanup = Cleanup::of(&broker).registration(&written_registration_id);
    for _ in 0..2 {
        let retrieved = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&read_vehicle_id)
            .send()
            .await?;
        expect_that!(retrieved.body(), has_attribute("speed", any_attribute().value(42)));
    }
    let written_vehicle = Entity::builder()
        .id(written_vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 56)
        .build()?;
    broker.entities().create(&written_vehicle).send().await?.done()?;
    let created = written_domain
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&written_vehicle_id)
        .send()
        .await?;
    expect_that!(created.body(), has_attribute("speed", any_attribute().value(56)));
    let reads = read_relay.arrivals().await;
    let read_carried: Vec<(usize, Method)> = reads.iter().map(|arrival| (arrival.connection, arrival.method.clone())).collect();
    expect_that!(read_carried, elements_are![eq(&(1, Method::GET)), eq(&(1, Method::GET))]);
    expect_that!(reads.iter().map(Arrival::connection_options).collect::<Vec<_>>(), each(is_empty()));
    expect_that!(read_relay.connections(), eq(1));
    let writes = written_relay.arrivals().await;
    let written_carried: Vec<(Method, Vec<String>)> = writes.iter().map(|arrival| (arrival.method.clone(), arrival.connection_options())).collect();
    expect_that!(written_carried, elements_are![eq(&(Method::POST, vec!["close".to_owned()]))]);
    broker.registrations().delete(&read_registration_id).send().await?;
    broker.registrations().delete(&written_registration_id).send().await?;
    Ok(())
}
