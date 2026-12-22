//! An entity a source aggregates for one of its registered blocks and leaves out for another keeps both.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::Lists,
    shared_averages::{AskedAverage, expect_average, mixing_units},
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Property, evolution::TemporalEntity},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: over a Room only broker B holds, registered in one block for temperature and a load recorded in two unit codes
/// within the hour and in another for pressure, Retrieve and Query as `aggregatedValues` avg with
/// pick=id,type,temperature,pressure answer both averages, 21 and 1013, without a warning
/// Clause: 4.3.6.3, 5.7.3.4, 5.7.4.4, 4.5.19
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7482_an_entity_left_out_for_one_registered_block_keeps_the_attributes_of_every_block() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    broker_b
        .temporal()
        .create_or_update(&mixing_units(&room_id, &room_type, 21)?)
        .send()
        .await?
        .created()?;
    let pressure = TemporalEntity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("pressure", Property::builder(1013).observed_at("2026-11-06T08:00:00Z".parse()?))
        .build()?;
    broker_b.temporal().create_or_update(&pressure).send().await?;
    let block = |names: &[&str]| -> Result<RegistrationInfo> {
        Ok(RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .property_names(names.iter().copied())
            .build()?)
    };
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(namespace.registration_id(1)?)
        .information([block(&["temperature", "load"])?, block(&["pressure"])?])
        .operations([DistributedOperation::RetrieveTemporal, DistributedOperation::QueryTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let asked = AskedAverage::under(Lists::picking("id,type,temperature,pressure")?);
    for (attribute, average) in [("temperature", 21), ("pressure", 1013)] {
        expect_average(&broker, (&room_id, &room_type), &asked, attribute, average).await?;
    }
    Ok(())
}
