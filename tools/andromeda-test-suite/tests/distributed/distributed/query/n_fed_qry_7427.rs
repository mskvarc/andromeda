//! A queried entity two sources type differently has the types of both.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
    type_matcher::{lists_type, type_count},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::Entity,
    query::type_selection,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: Query Entities selecting an Entity broker B holds as a Pond and broker C as a Basin answers it once, with both
/// types, each once
/// Clause: 4.16, 4.5.1, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_fed_qry_7427_a_queried_entity_two_sources_type_differently_has_the_types_of_both() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let pond_id = namespace.urn("Pond", 1)?;
    let pond_type = namespace.entity_type("Pond")?;
    let basin_type = namespace.entity_type("Basin")?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id(1)?)
        .registration(&namespace.registration_id(2)?);
    for (number, role, peer, entity_type, attribute) in [
        (1, BrokerRole::B, PeerRole::B, &pond_type, "depth"),
        (2, BrokerRole::C, PeerRole::C, &basin_type, "volume"),
    ] {
        let part = Entity::builder()
            .id(pond_id.clone())
            .entity_type(entity_type.clone())
            .property(attribute, 5)
            .build()?;
        broker::client(role)?.entities().create(&part).send().await?.done()?;
        let registration = CSourceRegistration::builder(broker::peer(peer)?)
            .id(namespace.registration_id(number)?)
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(entity_type.clone()).with_id(pond_id.clone())])
                .build()?])
            .operations([DistributedOperation::QueryEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
    }
    let queried = broker
        .with_accept(Accept::any())
        .entities()
        .query()
        .entity_type(type_selection::entity_type(&pond_type).or(&basin_type).build()?)
        .send()
        .await?;
    expect_that!(queried.items(), len(eq(1)));
    let pond = queried.items().first().or_fail()?;
    expect_that!(pond, type_count(2));
    expect_that!(pond, lists_type(&pond_type));
    expect_that!(pond, lists_type(&basin_type));
    Ok(())
}
