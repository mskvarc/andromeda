//! A purge between two brokers that are registered at each other is complete.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: with an inclusive registration of broker B at broker A and one of broker A at broker B, each naming the
/// `contextSourceAlias` of the other, Purge Entities by type at broker A answers 204, and neither broker holds a Vehicle
/// afterwards
/// Clause: 5.6.21.4, 4.3.6.4, 6.3.17
/// Recorded: broker B finds that its registration leads back to broker A, which has purged what it holds, so the loop leaves
/// nothing undone
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9924_a_purge_between_brokers_registered_at_each_other_is_complete() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker_a = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let mut cleanups = Vec::new();
    for (number, (holder, other, peer)) in [(&broker_a, &broker_b, PeerRole::B), (&broker_b, &broker_a, PeerRole::A)]
        .into_iter()
        .enumerate()
    {
        let vehicle = Entity::builder()
            .id(namespace.urn("Vehicle", number)?)
            .entity_type(vehicle_type.clone())
            .property("speed", 60)
            .build()?;
        holder.entities().create(&vehicle).send().await?.done()?;
        let registration_id = namespace.registration_id(number)?;
        let registration = CSourceRegistration::builder(broker::peer(peer)?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities([EntityInfo::new(vehicle_type.clone())]).build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::PurgeEntity])
            .context_source_alias(other.source_identity().send().await?.alias)
            .build()?;
        holder.registrations().register(&registration).send().await?;
        cleanups.push(Cleanup::of(holder).registration(&registration_id));
    }
    broker_a.entities().purge().entity_type(&vehicle_type).send().await?.done()?;
    for holder in [&broker_a, &broker_b] {
        let held = holder
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .entity_type(&vehicle_type)
            .locality(Locality::Local)
            .send()
            .await?;
        expect_that!(held.items(), is_empty());
    }
    Ok(())
}
