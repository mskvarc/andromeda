//! A purge between two brokers that are registered at each other is complete.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityId, NgsiLdMediaType},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Whether the registrations name the `contextSourceAlias` of the broker they lead to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alias {
    /// They do, so the loop is found before the request is forwarded into it.
    Named,
    /// They don't, so the broker the request comes back to finds it.
    Unnamed,
}

/// Pins: with an inclusive registration of broker B at broker A and one of broker A at broker B, both for the Vehicles of an
/// `idPattern` for buses and with or without the `contextSourceAlias` of the other, and a bus and a van at each broker,
/// Purge Entities of Vehicles at broker A answers 204, first with an `idPattern` that matches every one and then without,
/// and leaves nothing at broker A and the van at broker B
/// Clause: 5.6.21.4, 4.3.6.1, 4.3.6.4, 6.3.17
/// Recorded: broker B finds that its registration leads back to broker A, which has purged what it holds, so the loop leaves
/// nothing undone, neither in the purge nor in the query for the entities both patterns match
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9924_a_purge_between_brokers_registered_at_each_other_is_complete() -> Result<()> {
    for alias in [Alias::Named, Alias::Unnamed] {
        let namespace = Namespace::fresh();
        let broker_a = broker::front()?;
        let broker_b = broker::client(BrokerRole::B)?;
        let vehicle_type = namespace.entity_type("Vehicle")?;
        let mut cleanups = Vec::new();
        for (number, (holder, other, peer)) in [(&broker_a, &broker_b, PeerRole::B), (&broker_b, &broker_a, PeerRole::A)]
            .into_iter()
            .enumerate()
        {
            let registration_id = namespace.registration_id(number)?;
            let alias = match alias {
                Alias::Named => Some(other.source_identity().send().await?.alias),
                Alias::Unnamed => None,
            };
            let registration = CSourceRegistration::builder(broker::peer(peer)?)
                .id(registration_id.clone())
                .information([RegistrationInfo::builder()
                    .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Bus")?)])
                    .build()?])
                .mode(RegistrationMode::Inclusive)
                .operations([DistributedOperation::QueryEntity, DistributedOperation::PurgeEntity])
                .maybe_context_source_alias(alias)
                .build()?;
            holder.registrations().register(&registration).send().await?;
            cleanups.push(Cleanup::of(holder).registration(&registration_id));
        }
        let pattern = namespace.id_pattern("[A-Z][a-z]+")?;
        for (round, pattern) in [Some(pattern), None].into_iter().enumerate() {
            for (holder, offset) in [(&broker_a, 0), (&broker_b, 1)] {
                for kind in ["Bus", "Van"] {
                    let vehicle = Entity::builder()
                        .id(namespace.urn(kind, 2 * round + offset)?)
                        .entity_type(vehicle_type.clone())
                        .property("speed", 60)
                        .build()?;
                    holder.entities().create(&vehicle).locality(Locality::Local).send().await?.done()?;
                }
            }
            let entities = broker_a.entities();
            let purge = entities.purge().entity_type(&vehicle_type).maybe_id_pattern(pattern);
            purge.send().await?.done()?;
            for (holder, vans) in [(&broker_a, 0), (&broker_b, round + 1)] {
                let page = holder
                    .with_accept(Accept::new(NgsiLdMediaType::Json))
                    .entities()
                    .query()
                    .entity_type(&vehicle_type)
                    .locality(Locality::Local)
                    .send()
                    .await?;
                let mut held: Vec<EntityId> = page.items().iter().map(|entity| entity.id.clone()).collect();
                held.sort_unstable_by_key(ToString::to_string);
                let left: Vec<EntityId> = (0..vans).map(|earlier| namespace.urn("Van", 2 * earlier + 1)).collect::<Result<_, _>>()?;
                expect_that!(held, container_eq(left), "{alias:?}, round {round}");
            }
        }
    }
    Ok(())
}
