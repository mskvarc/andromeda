//! A hundred fan-outs to five domain brokers open at most five connections to each.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::{Cleanup, Removal},
    connection_counting_relay::{ConnectionCountingRelay, ConnectionEnd},
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::Entity,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// The domain brokers each query fans out to.
const DOMAINS: [BrokerRole; 5] = [BrokerRole::B, BrokerRole::C, BrokerRole::D, BrokerRole::E, BrokerRole::F];

/// How many queries fan out, one after the other.
const FAN_OUTS: usize = 100;

/// Pins: a hundred Query Entities by type on broker A, sent one after the other under the inclusive registrations of
/// brokers B to F, each holding one Vehicle and reached through a relay that counts its connections, each answer the
/// five Vehicles, and every domain receives a hundred GETs on at most five connections
/// Clause: 4.3.1, 5.7.2.4, 6.3.19
/// Recorded: Andromeda choice, not v1.9.1: a forwarded read keeps its connection open for the next request to the
/// source (RFC 9112 section 9.3), so the connections a source accepts are bounded by the forwards in flight to it, not
/// by the forwards it receives
#[gtest]
#[tokio::test]
async fn a_fed_con_7008_a_hundred_fan_outs_to_five_domain_brokers_open_at_most_five_connections_to_each() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let mut relays = Vec::with_capacity(DOMAINS.len());
    let mut vehicle_ids = Vec::with_capacity(DOMAINS.len());
    let mut registrations_cleanup = Cleanup::of(&broker);
    for role in DOMAINS {
        let name: &'static str = role.into();
        let vehicle_id = namespace.urn("Vehicle", name)?;
        let vehicle = Entity::builder()
            .id(vehicle_id.clone())
            .entity_type(vehicle_type.clone())
            .property("speed", 10)
            .build()?;
        broker::client(role)?.entities().create(&vehicle).send().await?.done()?;
        let relay = ConnectionCountingRelay::start(role, ConnectionEnd::Kept)?;
        let registration_id = namespace.registration_id(name)?;
        let registration = CSourceRegistration::builder(relay.endpoint().clone())
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::QueryEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        registrations_cleanup.remove(Removal::Registration(registration_id));
        relays.push(relay);
        vehicle_ids.push(vehicle_id);
    }
    for _ in 0..FAN_OUTS {
        let page = broker.with_accept(Accept::any()).entities().query().entity_type(&vehicle_type).send().await?;
        expect_that!(
            page.items(),
            unordered_elements_are![
                has_id(&vehicle_ids[0]),
                has_id(&vehicle_ids[1]),
                has_id(&vehicle_ids[2]),
                has_id(&vehicle_ids[3]),
                has_id(&vehicle_ids[4])
            ]
        );
    }
    for relay in &relays {
        let arrivals = relay.arrivals().await;
        expect_that!(arrivals, len(eq(FAN_OUTS)));
        expect_that!(
            arrivals.iter().map(|arrival| arrival.method.clone()).collect::<Vec<_>>(),
            each(eq(&Method::GET))
        );
        expect_that!(relay.connections(), le(DOMAINS.len()));
    }
    Ok(())
}
