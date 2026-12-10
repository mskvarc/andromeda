//! A query whose result fits one page reaches each matching domain broker once.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
    recording_relay::RecordingRelay,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::Entity,
    registration::{CSourceRegistration, EntityInfo, OperationGroup, RegistrationInfo, RegistrationMode},
};

/// Pins: Query Entities by type on broker A, under inclusive registrations advertising `retrieveOps` of brokers B and
/// C as domains, each holding two Vehicles and reached through a relay that records what it receives, answers the four
/// Vehicles on one page, and each domain receives one request, a GET Query Entities
/// Clause: 4.3.1, 4.3.4, 5.7.2.4, 5.5.9
#[gtest]
#[tokio::test]
async fn n_fed_arc_7601_a_query_whose_result_fits_one_page_reaches_each_matching_domain_broker_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let relay_b = RecordingRelay::start(BrokerRole::B)?;
    let relay_c = RecordingRelay::start(BrokerRole::C)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_b1_id = namespace.urn("Vehicle", "b1")?;
    let vehicle_b2_id = namespace.urn("Vehicle", "b2")?;
    let vehicle_c1_id = namespace.urn("Vehicle", "c1")?;
    let vehicle_c2_id = namespace.urn("Vehicle", "c2")?;
    let registration_b_id = namespace.registration_id("b")?;
    let registration_c_id = namespace.registration_id("c")?;
    for (role, relay, registration_id, held) in [
        (BrokerRole::B, &relay_b, &registration_b_id, [&vehicle_b1_id, &vehicle_b2_id]),
        (BrokerRole::C, &relay_c, &registration_c_id, [&vehicle_c1_id, &vehicle_c2_id]),
    ] {
        let domain = broker::client(role)?;
        for id in held {
            let vehicle = Entity::builder()
                .id(id.clone())
                .entity_type(vehicle_type.clone())
                .property("speed", 10)
                .build()?;
            domain.entities().create(&vehicle).send().await?.done()?;
        }
        let registration = CSourceRegistration::builder(relay.endpoint().clone())
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            // `retrieveOps` rather than `federationOps`: through `federationOps` the discoveries and Subscriptions of
            // other tests in the tenant would reach the domains, filling the journals and placing Subscriptions there.
            .operations([OperationGroup::RetrieveOps])
            .build()?;
        broker.registrations().register(&registration).send().await?;
    }
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registrations_cleanup = Cleanup::of(&broker).registration(&registration_b_id).registration(&registration_c_id);
    let page = broker.with_accept(Accept::any()).entities().query().entity_type(&vehicle_type).send().await?;
    expect_that!(
        page.items(),
        unordered_elements_are![has_id(&vehicle_b1_id), has_id(&vehicle_b2_id), has_id(&vehicle_c1_id), has_id(&vehicle_c2_id)]
    );
    expect_that!(page.next(), none());
    let query = SourceRequest::new(Method::GET, "/ngsi-ld/v1/entities");
    for relay in [&relay_b, &relay_c] {
        expect_that!(relay.journal().await, len(eq(1)));
        expect_that!(relay.received_matching(&query).await?, len(eq(1)));
    }
    Ok(())
}
