//! A purge under an `idPattern` deletes at a Context Source only what its registration covers too.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityId, NgsiLdMediaType},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over two Vehicles named as buses and one named as a van at broker B, whose registration at broker A covers the
/// Vehicles of an `idPattern` for buses, Purge Entities of Vehicles at broker A answers 204 and deletes there the first bus
/// alone with an `idPattern` that matches it alone, and then the second bus, not the van, with one that matches all three
/// Clause: 4.3.6.1, 5.6.21.4, 5.12
/// Recorded: clause 4.3.6.1 gives the Context Broker the responsibility "to respect the registration parameters when issuing
/// distributed requests", and a request has one `idPattern`
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9921_a_purge_under_a_pattern_deletes_at_a_source_only_what_its_registration_covers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let [first_bus, second_bus, van] = [namespace.urn("Bus", 1)?, namespace.urn("Bus", 2)?, namespace.urn("Van", 1)?];
    for id in [&first_bus, &second_bus, &van] {
        let vehicle = Entity::builder()
            .id(id.clone())
            .entity_type(vehicle_type.clone())
            .property("speed", 60)
            .build()?;
        broker_b.entities().create(&vehicle).send().await?.done()?;
    }
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Bus")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity, DistributedOperation::PurgeEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);

    for (pattern, left) in [
        (namespace.id_pattern_ending("Bus", "1")?, vec![second_bus, van.clone()]),
        (namespace.id_pattern("[A-Z][a-z]+")?, vec![van]),
    ] {
        let entities = broker.entities();
        entities.purge().entity_type(&vehicle_type).id_pattern(pattern.clone()).send().await?.done()?;
        let page = broker_b
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .entity_type(&vehicle_type)
            .locality(Locality::Local)
            .send()
            .await?;
        let mut held: Vec<EntityId> = page.items().iter().map(|entity| entity.id.clone()).collect();
        held.sort_unstable_by_key(ToString::to_string);
        expect_that!(held, container_eq(left), "{pattern}");
    }
    Ok(())
}
