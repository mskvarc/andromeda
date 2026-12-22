//! An Attribute only a registration names withholds nothing of its source's part.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    shared_averages::{AskedAverage, expect_average, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{EntityTypeName, Property, evolution::TemporalEntity},
    query::EntitySplitting,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: under a registration of broker B declaring temperature and humidity, over Rooms broker B recorded a temperature of
/// 21 of and never a humidity, Retrieve and Query as `aggregatedValues` avg naming no Attribute, split or not, answer without
/// a warning the average 24 of a Room this broker holds with temperature 27 and humidity 40, and 21 of one it does not hold
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.19
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7492_an_attribute_only_a_registration_names_withholds_nothing_of_its_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let shared_id = namespace.urn("Room", 1)?;
    let shared_type = namespace.entity_type("Room")?;
    let remote_id = namespace.urn("Hall", 1)?;
    let remote_type = namespace.entity_type("Hall")?;
    let held_here = TemporalEntity::builder()
        .id(shared_id.clone())
        .entity_type(shared_type.clone())
        .property("temperature", Property::builder(27).observed_at("2026-11-06T08:30:00Z".parse()?))
        .property("humidity", Property::builder(40).observed_at("2026-11-06T08:30:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&held_here).send().await?.created()?;
    for (id, entity_type) in [(&shared_id, &shared_type), (&remote_id, &remote_type)] {
        broker_b
            .temporal()
            .create_or_update(&temperature_at(id, entity_type, 0, 21)?)
            .send()
            .await?
            .created()?;
    }
    let declaring = |entity_type: &EntityTypeName| -> Result<RegistrationInfo> {
        Ok(RegistrationInfo::builder()
            .entities([EntityInfo::new(entity_type.clone())])
            .property_names(["temperature", "humidity"])
            .build()?)
    };
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(namespace.registration_id(1)?)
        .information([declaring(&shared_type)?, declaring(&remote_type)?])
        .operations([DistributedOperation::RetrieveTemporal, DistributedOperation::QueryTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for splitting in [None, Some(EntitySplitting::Split)] {
        let asked = AskedAverage {
            splitting,
            ..AskedAverage::default()
        };
        expect_average(&broker, (&shared_id, &shared_type), &asked, "temperature", 24).await?;
        expect_average(&broker, (&remote_id, &remote_type), &asked, "temperature", 21).await?;
    }
    Ok(())
}
