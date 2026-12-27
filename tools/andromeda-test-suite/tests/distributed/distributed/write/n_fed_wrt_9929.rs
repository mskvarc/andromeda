//! A merge sent with `local=false` goes no further than a source registered with `localOnly`.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, EntityFragment},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationManagementInfo, RegistrationMode},
};

/// Pins: with a Vehicle registered at broker A as a redirect to broker B whose management `localOnly` is true, and at B as
/// inclusive to broker C, Merge Entity sent to A with local false changes speed at B and leaves it at C
/// Clause: 5.6.17.4, 5.5.13, 5.2.34, 6.3.18
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9929_a_merge_with_local_false_stays_at_a_source_registered_as_local_only() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let broker_c = broker::client(BrokerRole::C)?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 42)
        .build()?;
    for holder in [&broker_b, &broker_c] {
        holder.entities().create(&vehicle).locality(Locality::Local).send().await?.done()?;
    }
    let information = RegistrationInfo::builder()
        .entities([EntityInfo::new(vehicle_type.clone()).with_id(vehicle_id.clone())])
        .build()?;
    let onward_id = namespace.registration_id(1)?;
    let onward = CSourceRegistration::builder(broker::peer(PeerRole::C)?)
        .id(onward_id.clone())
        .information([information.clone()])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::MergeEntity])
        .build()?;
    broker_b.registrations().register(&onward).send().await?;
    let _onward_cleanup = Cleanup::of(&broker_b).registration(&onward_id);
    let local_only_id = namespace.registration_id(2)?;
    let local_only = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(local_only_id.clone())
        .information([information])
        .mode(RegistrationMode::Redirect)
        .operations([DistributedOperation::MergeEntity])
        .management(RegistrationManagementInfo::builder().locality(Locality::Local).build()?)
        .build()?;
    broker.registrations().register(&local_only).send().await?;
    let _local_only_cleanup = Cleanup::of(&broker).registration(&local_only_id);

    let faster = EntityFragment::builder().property("speed", 99).build()?;
    // A merge that names no type matches every registration of a type without an id (clause 5.12), another test's too.
    broker
        .entities()
        .merge(&vehicle_id, &faster)
        .entity_type(&vehicle_type)
        .locality(Locality::Distributed)
        .send()
        .await?
        .done()?;
    for (holder, speed) in [(&broker_b, 99), (&broker_c, 42)] {
        let held = holder.entities().retrieve(&vehicle_id).locality(Locality::Local).send().await?;
        expect_that!(held.body(), has_attribute("speed", any_attribute().value(speed)));
    }
    Ok(())
}
