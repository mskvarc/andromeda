//! A write to an Attribute named by its IRI reaches that Attribute at the peer broker.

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
    model::{AttributeName, Entity},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: with a Vehicle registered as a redirect to broker B, Delete Attribute sent to broker A for one Attribute named by its
/// IRI answers 204 and deletes that Attribute at B. Sent for an Attribute whose IRI holds the path of a second Vehicle after
/// `/../` segments, it deletes nothing there
/// Clause: 5.6.5.4, 4.3.6.2, 4.6.2, 6.7.3.2
/// Recorded: the name is one segment of the path, so its `/` and `..` address no other resource of the source
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9928_a_forwarded_delete_reaches_the_attribute_its_iri_names_and_nothing_else() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let (first, second) = (namespace.urn("Vehicle", 1)?, namespace.urn("Vehicle", 2)?);
    let speed: AttributeName = "https://example.org/speed".parse()?;
    let straying: AttributeName = format!("https://example.org/a/../../../../../{second}").parse()?;
    for vehicle_id in [&first, &second] {
        let vehicle = Entity::builder()
            .id(vehicle_id.clone())
            .entity_type(vehicle_type.clone())
            .property(speed.clone(), 42)
            .property("brandName", "Mercedes")
            .build()?;
        broker_b.entities().create(&vehicle).locality(Locality::Local).send().await?.done()?;
    }
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id(first.clone())])
            .build()?])
        .mode(RegistrationMode::Redirect)
        .operations([DistributedOperation::DeleteAttrs, DistributedOperation::RetrieveEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);

    let strayed = broker.entities().delete_attribute(&first, &straying).send().await;
    expect_that!(strayed.is_ok_and(|answer| answer.done().is_ok()), eq(false));
    for vehicle_id in [&first, &second] {
        let held = broker_b.entities().retrieve(vehicle_id).locality(Locality::Local).send().await?;
        expect_that!(held.body(), has_attribute(speed.as_str(), any_attribute().value(42)));
    }

    broker.entities().delete_attribute(&first, &speed).send().await?.done()?;
    let held = broker_b.entities().retrieve(&first).locality(Locality::Local).send().await?;
    expect_that!(held.body(), lacks_attribute(speed.as_str()));
    expect_that!(held.body(), has_attribute("brandName", any_attribute().value("Mercedes")));
    Ok(())
}
