//! A purge whose filter reads an Attribute it deletes still deletes the others at a Context Source.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::lacks_attribute,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{AttributeName, Entity, NgsiLdMediaType},
    query::{Locality, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// How often each round purges, since purges that spoil each other's filter do so by chance.
const REPEATS: usize = 5;

/// How broker B is registered at broker A.
#[derive(Clone, Copy, Debug)]
enum Registered {
    /// Once, with an information element for the speed and one for the brand.
    InTwoElements,
    /// Twice, for the speed and for the brand.
    Twice,
    /// Twice, for the speed and for every Attribute.
    TwiceForTheSpeed,
}

/// Pins: over a Vehicle at broker B with a speed of 60, a brand and an owner, Purge Entities by type at broker A with a q
/// for a speed above 5 and `drop` speed and brand answers 204 and deletes both there, whether one inclusive registration
/// of broker B names them in two information elements, two registrations name one each, or one names the speed and
/// another no Attribute
/// Clause: 5.6.21.4, 4.3.6.1, 4.3.6.3
/// Recorded: clause 5.6.21.4 runs a Query Entities operation "to retrieve a list of ids of Entities for deletion", and
/// deletes the Attributes "thereafter"
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9915_a_purge_deletes_beside_the_attribute_its_filter_reads() -> Result<()> {
    for registered in [Registered::InTwoElements, Registered::Twice, Registered::TwiceForTheSpeed] {
        for _ in 0..REPEATS {
            let namespace = Namespace::fresh();
            let broker = broker::front()?;
            let broker_b = broker::client(BrokerRole::B)?;
            let vehicle_type = namespace.entity_type("Vehicle")?;
            let vehicle_id = namespace.urn("Vehicle", 1)?;
            let (speed, brand) = ("speed".parse::<AttributeName>()?, "brand".parse::<AttributeName>()?);
            let vehicle = Entity::builder()
                .id(vehicle_id.clone())
                .entity_type(vehicle_type.clone())
                .property(speed.clone(), 60)
                .property(brand.clone(), "X")
                .property("owner", "Ana")
                .build()?;
            broker_b.entities().create(&vehicle).send().await?.done()?;
            let of_type = || RegistrationInfo::builder().entities([EntityInfo::new(vehicle_type.clone())]);
            let naming = |name: &AttributeName| of_type().property_names([name.clone()]).build();
            let registrations = match registered {
                Registered::InTwoElements => vec![vec![naming(&speed)?, naming(&brand)?]],
                Registered::Twice => vec![vec![naming(&speed)?], vec![naming(&brand)?]],
                Registered::TwiceForTheSpeed => vec![vec![naming(&speed)?], vec![of_type().build()?]],
            };
            let registration_ids = [namespace.registration_id(1)?, namespace.registration_id(2)?];
            let _cleanup = registration_ids.iter().fold(Cleanup::of(&broker), Cleanup::registration);
            for (registration_id, information) in registration_ids.iter().zip(registrations) {
                let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
                    .id(registration_id.clone())
                    .information(information)
                    .mode(RegistrationMode::Inclusive)
                    .operations([DistributedOperation::PurgeEntity])
                    .build()?;
                broker.registrations().register(&registration).send().await?;
            }

            broker
                .entities()
                .purge()
                .entity_type(&vehicle_type)
                .q(q::attr(&speed).gt(5))
                .drop(vec![speed.clone(), brand.clone()])
                .send()
                .await?
                .done()?;
            let held = broker_b
                .with_accept(Accept::new(NgsiLdMediaType::Json))
                .entities()
                .retrieve(&vehicle_id)
                .locality(Locality::Local)
                .send()
                .await?
                .into_body();
            expect_that!(held, lacks_attribute("speed"), "{registered:?}");
            expect_that!(held, lacks_attribute("brand"), "{registered:?}");
        }
    }
    Ok(())
}
