//! A purge of Attributes its own filter reads deletes each of them, though each is registered apart at one Context Source.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{AttributeName, Entity, EntityId},
    query::{Locality, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// The Entities one of the registrations names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Registered {
    /// Every Vehicle.
    Each,
    /// The first Vehicle by its `id`.
    First,
}

/// Pins: with three inclusive registrations of broker B at broker F, one each for the speed, the size and the weight of
/// Vehicles, and two Vehicles at broker B that match the filter and a third that doesn't, Purge Entities at broker F with a
/// `q` for all three and `drop` for all three answers 204, and leaves of the first two what no registration covers and the
/// third as it was. So it does where the weight is registered for the first Vehicle alone, which keeps the weight of the
/// second
/// Clause: 5.6.21.4, 5.12
/// Recorded: clause 5.6.21.4 has the broker "retrieve a list of ids of Entities for deletion" and delete "thereafter", so
/// what goes under one registration changes no selection under another. Broker F keeps at most two forwarded requests in
/// flight, so of three purges one would come after another is done
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9925_a_purge_deletes_every_filtered_attribute_that_is_registered_apart() -> Result<()> {
    for weighed in [Registered::Each, Registered::First] {
        let namespace = Namespace::fresh();
        let broker = broker::client(BrokerRole::F)?;
        let broker_b = broker::client(BrokerRole::B)?;
        let vehicle_type = namespace.entity_type("Vehicle")?;
        let [speed, size, weight] = [
            "speed".parse::<AttributeName>()?,
            "size".parse::<AttributeName>()?,
            "weight".parse::<AttributeName>()?,
        ];
        let ids: [EntityId; 3] = [namespace.urn("Vehicle", 1)?, namespace.urn("Vehicle", 2)?, namespace.urn("Vehicle", 3)?];
        for (id, held_speed) in ids.iter().zip([60, 60, 1]) {
            let vehicle = Entity::builder()
                .id(id.clone())
                .entity_type(vehicle_type.clone())
                .property("speed", held_speed)
                .property("size", 5)
                .property("weight", 900)
                .property("brand", "Mercedes")
                .build()?;
            broker_b.entities().create(&vehicle).locality(Locality::Local).send().await?.done()?;
        }
        let registration_ids = [namespace.registration_id(1)?, namespace.registration_id(2)?, namespace.registration_id(3)?];
        let _cleanup = registration_ids.iter().fold(Cleanup::of(&broker), Cleanup::registration);
        for (registration_id, (name, registered)) in registration_ids
            .iter()
            .zip([(&speed, Registered::Each), (&size, Registered::Each), (&weight, weighed)])
        {
            let vehicles = EntityInfo::new(vehicle_type.clone());
            let vehicles = match registered {
                Registered::Each => vehicles,
                Registered::First => vehicles.with_id(ids[0].clone()),
            };
            let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
                .id(registration_id.clone())
                .information([RegistrationInfo::builder().entities([vehicles]).property_names([name.clone()]).build()?])
                .mode(RegistrationMode::Inclusive)
                .operations([DistributedOperation::QueryEntity, DistributedOperation::PurgeEntity])
                .build()?;
            broker.registrations().register(&registration).send().await?;
        }

        broker
            .entities()
            .purge()
            .entity_type(&vehicle_type)
            .q(q::attr(&speed).gt(5).and(q::attr(&size).gt(3)).and(q::attr(&weight).gt(1)))
            .drop(vec![speed.clone(), size.clone(), weight.clone()])
            .send()
            .await?
            .done()?;

        for (id, is_matched, keeps_weight) in [(&ids[0], true, false), (&ids[1], true, weighed == Registered::First), (&ids[2], false, true)] {
            let retrieved = broker_b
                .with_accept(Accept::any())
                .entities()
                .retrieve(id)
                .locality(Locality::Local)
                .send()
                .await?;
            let left = retrieved.body();
            for (name, is_kept) in [("brand", true), ("speed", !is_matched), ("size", !is_matched), ("weight", keeps_weight)] {
                let held = left.attribute(&name.parse::<AttributeName>()?);
                expect_that!(held.is_some(), eq(is_kept), "{weighed:?} {id} {name}");
            }
        }
    }
    Ok(())
}
