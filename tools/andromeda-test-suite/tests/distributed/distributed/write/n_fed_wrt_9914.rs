//! A purge with `drop` or `keep` deletes at a Context Source only the Attributes its registration names.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::{has_attribute, lacks_attribute},
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{AttributeName, Entity, NgsiLdMediaType},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// What a round purges.
#[derive(Clone, Copy, Debug)]
enum Purged {
    /// `drop=owner`, which the registration doesn't name.
    DropOther,
    /// `drop=speed,owner`, of which it names the first.
    DropBoth,
    /// `keep=speed`, which leaves nothing the registration names to delete.
    KeepRegistered,
    /// `keep=owner`, which leaves the speed out.
    KeepOther,
}

/// How the Vehicle is offered.
#[derive(Clone, Copy, Debug)]
enum Offered {
    /// By a registration of its type in this mode.
    ByType(RegistrationMode),
    /// By an exclusive registration, which has to name its id.
    Exclusively,
}

/// Pins: over a Vehicle at broker B with a speed, an owner and a brand, of which the registration of broker B at broker A
/// names the speed alone, Purge Entities by type at broker A answers 204 and deletes there the speed with `drop` speed and
/// owner and with `keep` owner, and nothing with `drop` owner and with `keep` speed, whether the registration is
/// inclusive, redirect or exclusive
/// Clause: 4.3.6.1, 5.6.21.4, Table 6.4.3.3-1
/// Recorded: clause 4.3.6.1 has the Context Broker respect a registration for "any kind of context data", with "attribute
/// names" in its list, and clause 5.6.21.4 forwards "matching input data"
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9914_drop_and_keep_delete_at_a_source_only_registered_attributes() -> Result<()> {
    for offered in [
        Offered::ByType(RegistrationMode::Inclusive),
        Offered::ByType(RegistrationMode::Redirect),
        Offered::Exclusively,
    ] {
        for purged in [Purged::DropOther, Purged::DropBoth, Purged::KeepRegistered, Purged::KeepOther] {
            let namespace = Namespace::fresh();
            let broker = broker::front()?;
            let broker_b = broker::client(BrokerRole::B)?;
            let vehicle_type = namespace.entity_type("Vehicle")?;
            let vehicle_id = namespace.urn("Vehicle", 1)?;
            let [speed, owner, brand] = ["speed", "owner", "brand"].map(str::parse::<AttributeName>);
            let (speed, owner, brand) = (speed?, owner?, brand?);
            let vehicle = Entity::builder()
                .id(vehicle_id.clone())
                .entity_type(vehicle_type.clone())
                .property(speed.clone(), 60)
                .property(owner.clone(), "Ana")
                .property(brand.clone(), "X")
                .build()?;
            broker_b.entities().create(&vehicle).send().await?.done()?;
            let of_type = EntityInfo::new(vehicle_type.clone());
            let (mode, covered) = match offered {
                Offered::ByType(mode) => (mode, of_type),
                Offered::Exclusively => (RegistrationMode::Exclusive, of_type.with_id(vehicle_id.clone())),
            };
            let registration_id = namespace.registration_id(1)?;
            let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
                .id(registration_id.clone())
                .information([RegistrationInfo::builder().entities([covered]).property_names([speed.clone()]).build()?])
                .mode(mode)
                .operations([DistributedOperation::PurgeEntity])
                .build()?;
            broker.registrations().register(&registration).send().await?;
            let _cleanup = Cleanup::of(&broker).registration(&registration_id);

            let entities = broker.entities();
            let purge = entities.purge().entity_type(&vehicle_type);
            match purged {
                Purged::DropOther => purge.drop(vec![owner.clone()]).send().await?.done()?,
                Purged::DropBoth => purge.drop(vec![speed.clone(), owner.clone()]).send().await?.done()?,
                Purged::KeepRegistered => purge.keep(vec![speed.clone()]).send().await?.done()?,
                Purged::KeepOther => purge.keep(vec![owner.clone()]).send().await?.done()?,
            }
            let held = broker_b
                .with_accept(Accept::new(NgsiLdMediaType::Json))
                .entities()
                .retrieve(&vehicle_id)
                .locality(Locality::Local)
                .send()
                .await?
                .into_body();
            expect_that!(held, has_attribute("owner", any_attribute().value("Ana")), "{offered:?} {purged:?}");
            expect_that!(held, has_attribute("brand", any_attribute().value("X")), "{offered:?} {purged:?}");
            match purged {
                Purged::DropOther | Purged::KeepRegistered => expect_that!(held, has_attribute("speed", any_attribute().value(60)), "{offered:?} {purged:?}"),
                Purged::DropBoth | Purged::KeepOther => expect_that!(held, lacks_attribute("speed"), "{offered:?} {purged:?}"),
            }
        }
    }
    Ok(())
}
