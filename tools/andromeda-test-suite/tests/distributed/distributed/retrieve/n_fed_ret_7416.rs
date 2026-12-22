//! An entity two holders type differently is retrieved with the types of both.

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
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: Retrieve Entity of an Entity this broker holds as a Pond and a Lake and broker B as a Pond and a Basin answers the
/// three types, each once, under an inclusive and under an auxiliary registration of broker B
/// Clause: 4.16, 4.5.1, 5.7.1.4, 4.3.6.2
#[gtest]
#[tokio::test]
async fn n_fed_ret_7416_an_entity_two_holders_type_differently_is_retrieved_with_the_types_of_both() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let pond_type = namespace.entity_type("Pond")?;
    let lake_type = namespace.entity_type("Lake")?;
    let basin_type = namespace.entity_type("Basin")?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id(1)?)
        .registration(&namespace.registration_id(2)?);
    for (number, mode) in [(1, RegistrationMode::Inclusive), (2, RegistrationMode::Auxiliary)] {
        let pond_id = namespace.urn("Pond", number)?;
        let here = Entity::builder()
            .id(pond_id.clone())
            .entity_type(vec![pond_type.clone(), lake_type.clone()])
            .property("depth", 5)
            .build()?;
        broker.entities().create(&here).send().await?.done()?;
        let there = Entity::builder()
            .id(pond_id.clone())
            .entity_type(vec![pond_type.clone(), basin_type.clone()])
            .property("volume", 70)
            .build()?;
        broker_b.entities().create(&there).send().await?.done()?;
        let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
            .id(namespace.registration_id(number)?)
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(pond_type.clone()).with_id(pond_id.clone())])
                .build()?])
            .mode(mode)
            .operations([DistributedOperation::RetrieveEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        let retrieved = broker.with_accept(Accept::any()).entities().retrieve(&pond_id).send().await?;
        expect_that!(retrieved.body(), type_count(3), "{mode:?}");
        for entity_type in [&pond_type, &lake_type, &basin_type] {
            expect_that!(retrieved.body(), lists_type(entity_type), "{mode:?}");
        }
    }
    Ok(())
}
