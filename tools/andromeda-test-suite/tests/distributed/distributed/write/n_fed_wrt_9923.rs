//! Two purges of the same Entities at one Context Source don't report each other's work as a failure.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// How many Vehicles both purges select, for them to meet at one.
const VEHICLES: usize = 50;

/// Pins: over 50 Vehicles at broker B, which two inclusive registrations at broker A cover, one for their speed and one for
/// their brand, Purge Entities by type at broker A answers 204, and broker B holds no Vehicle afterwards
/// Clause: 5.6.21.4, 4.3.6.3
/// Recorded: each registration is sent a purge of the whole Vehicles, and either deletes the ones the other has selected
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9923_two_purges_of_the_same_entities_at_a_source_are_both_complete() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    for number in 0..VEHICLES {
        let vehicle = Entity::builder()
            .id(namespace.urn("Vehicle", number)?)
            .entity_type(vehicle_type.clone())
            .property("speed", 60)
            .property("brand", "X")
            .build()?;
        broker_b.entities().create(&vehicle).send().await?.done()?;
    }
    let registration_ids = [namespace.registration_id(1)?, namespace.registration_id(2)?];
    let _cleanup = registration_ids.iter().fold(Cleanup::of(&broker), Cleanup::registration);
    for (registration_id, name) in registration_ids.iter().zip(["speed", "brand"]) {
        let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(vehicle_type.clone())])
                .property_names([name])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::PurgeEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
    }
    broker.entities().purge().entity_type(&vehicle_type).send().await?.done()?;
    let held = broker_b
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&vehicle_type)
        .locality(Locality::Local)
        .send()
        .await?;
    verify_that!(held.items(), is_empty())
}
