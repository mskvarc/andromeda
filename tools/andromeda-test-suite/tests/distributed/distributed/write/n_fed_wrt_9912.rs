//! A purge deletes at a Context Source only what its registration covers.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole, problem::answered};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::RegisterContextSource},
    model::{Entity, EntityId, NgsiLdMediaType, RawJson},
    query::{Locality, q, type_selection},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// How a round registers broker B and purges at broker A.
#[derive(Clone, Copy, Debug)]
enum Coverage {
    /// Vehicles by an `idPattern`, purged by their type.
    Pattern,
    /// One Vehicle by its `id`, purged by its type.
    Id,
    /// Vehicles, purged by the types Vehicle and Bus.
    OneOfTheTypes,
    /// Vehicles, purged by a q alone.
    NoTypeAsked,
}

/// Pins: over Entities at broker B with a speed of 60, Purge Entities at broker A answers 204 and deletes there those the
/// inclusive registration of broker B covers, and no other: with Vehicles registered by an `idPattern` or an `id` a purge by
/// type leaves the Vehicle outside it, and with Vehicles registered by type a purge by the types Vehicle and Bus, or by a q
/// alone, leaves the Bus
/// Clause: 4.3.6.1, 5.6.21.4, 5.12
/// Recorded: clause 4.3.6.1 gives the Context Broker the responsibility "to respect the registration parameters when issuing
/// distributed requests"
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9912_a_purge_deletes_at_a_source_only_what_its_registration_covers() -> Result<()> {
    for coverage in [Coverage::Pattern, Coverage::Id, Coverage::OneOfTheTypes, Coverage::NoTypeAsked] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let broker_b = broker::client(BrokerRole::B)?;
        let (vehicle_type, bus_type) = (namespace.entity_type("Vehicle")?, namespace.entity_type("Bus")?);
        let speed = namespace.attribute("speed")?;
        let covered = namespace.urn("Vehicle", "a-1")?;
        let left = match coverage {
            Coverage::Pattern | Coverage::Id => namespace.urn("Vehicle", "b-1")?,
            Coverage::OneOfTheTypes | Coverage::NoTypeAsked => namespace.urn("Bus", 1)?,
        };
        let left_type = match coverage {
            Coverage::Pattern | Coverage::Id => &vehicle_type,
            Coverage::OneOfTheTypes | Coverage::NoTypeAsked => &bus_type,
        };
        for (id, entity_type) in [(&covered, &vehicle_type), (&left, left_type)] {
            let entity = Entity::builder()
                .id(id.clone())
                .entity_type(entity_type.clone())
                .property(speed.clone(), 60)
                .build()?;
            broker_b.entities().create(&entity).send().await?.done()?;
        }
        let entry = EntityInfo::new(vehicle_type.clone());
        let entry = match coverage {
            Coverage::Pattern => entry.with_id_pattern(namespace.id_pattern_ending("Vehicle", "a-.*")?),
            Coverage::Id => entry.with_id(covered.clone()),
            Coverage::OneOfTheTypes | Coverage::NoTypeAsked => entry,
        };
        let registration_id = namespace.registration_id(1)?;
        let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities([entry]).build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::PurgeEntity])
            .build()?;
        // The model refuses a registration property, so it is written as text. A purge that names no type matches every
        // registration of the tenant, and the csf over the property leaves this one alone.
        let own = namespace.attribute("tier")?;
        let property: RawJson = r#"{"type": "Property", "value": "own"}"#.parse()?;
        let document = UncheckedDocument::try_from(registration.render())?.set_member(own.as_str(), &property);
        let request = broker
            .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
            .document(&document);
        expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
        let _cleanup = Cleanup::of(&broker).registration(&registration_id);

        let entity_type = match coverage {
            Coverage::Pattern | Coverage::Id => Some(type_selection::entity_type(&vehicle_type).build()?),
            Coverage::OneOfTheTypes => Some(type_selection::entity_type(&vehicle_type).or(&bus_type).build()?),
            Coverage::NoTypeAsked => None,
        };
        let filter = match coverage {
            Coverage::Pattern | Coverage::Id | Coverage::OneOfTheTypes => None,
            Coverage::NoTypeAsked => Some(q::attr(&speed).gt(50).build()?),
        };
        broker
            .entities()
            .purge()
            .maybe_entity_type(entity_type)
            .maybe_q(filter)
            .csf(q::attr(&own).eq("own"))
            .send()
            .await?
            .done()?;
        let held = broker_b
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .entity_type(type_selection::entity_type(&vehicle_type).or(&bus_type))
            .locality(Locality::Local)
            .send()
            .await?;
        let held: Vec<EntityId> = held.items().iter().map(|entity| entity.id.clone()).collect();
        expect_that!(held, container_eq([left]), "{coverage:?}");
    }
    Ok(())
}
