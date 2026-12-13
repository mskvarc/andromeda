//! Every write forwarded to a domain broker asks it to close the connection.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    connection_counting_relay::{ConnectionCountingRelay, ConnectionEnd},
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
    problem::answered,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{Attribute, AttributeName, Entity, NgsiLdMediaType, Property},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: a Create Entity, a Partial Attribute Update and a Delete Entity on broker A under a redirect registration of
/// broker B reached through a relay that counts its connections each take effect on B and reach it on a connection of
/// their own, asking with the `Connection` option `close` that B close it after the answer
/// Clause: 4.3.1, 4.3.6.3, 5.6.1.4, 5.6.4.4, 5.6.6.4, 6.3.19
/// Recorded: Andromeda choice, not v1.9.1: a forwarded write closes its connection after the answer (RFC 9112 section
/// 9.6), so no request after it meets that connection
#[gtest]
#[tokio::test]
async fn a_fed_con_7003_every_write_forwarded_to_a_domain_broker_asks_it_to_close_the_connection() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let domain = broker::client(BrokerRole::B)?;
    let relay = ConnectionCountingRelay::start(BrokerRole::B, ConnectionEnd::Kept)?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(relay.endpoint().clone())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id(vehicle_id.clone())])
            .build()?])
        .mode(RegistrationMode::Redirect)
        .operations([
            DistributedOperation::CreateEntity,
            DistributedOperation::UpdateAttrs,
            DistributedOperation::DeleteEntity,
        ])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 56)
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let created = domain
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&vehicle_id)
        .send()
        .await?;
    expect_that!(created.body(), has_attribute("speed", any_attribute().value(56)));
    let patch = Attribute::from(Property::builder(150).build()?).into_patch();
    broker
        .entities()
        .update_attribute(&vehicle_id, &"speed".parse::<AttributeName>()?, patch)
        .send()
        .await?
        .done()?;
    let updated = domain
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&vehicle_id)
        .send()
        .await?;
    expect_that!(updated.body(), has_attribute("speed", any_attribute().value(150)));
    broker.entities().delete(&vehicle_id).send().await?.done()?;
    let deleted = domain.with_responses().with_accept(Accept::any()).entities().retrieve(&vehicle_id).send().await;
    expect_that!(&deleted, answered(StatusCode::NOT_FOUND));
    let arrivals = relay.arrivals().await;
    let carried: Vec<(usize, Method, Vec<String>)> = arrivals
        .iter()
        .map(|arrival| (arrival.connection, arrival.method.clone(), arrival.connection_options()))
        .collect();
    let close = vec!["close".to_owned()];
    expect_that!(
        carried,
        elements_are![
            eq(&(1, Method::POST, close.clone())),
            eq(&(2, Method::PATCH, close.clone())),
            eq(&(3, Method::DELETE, close.clone()))
        ]
    );
    expect_that!(relay.connections(), eq(3));
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
