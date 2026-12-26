//! A `datasetId` with query delimiters reaches the peer broker as it was sent.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    attribute_member::Member,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    evolution_matcher::has_evolution,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::InstanceSelection},
    model::{AttributeName, NgsiLdMediaType, Property, evolution::TemporalEntity},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: with a Vehicle registered as a redirect to broker B, Delete Attribute speed from its Temporal Evolution sent to
/// broker A for the `datasetId` `...:a+b&deleteAll=true` deletes the instances of that dataset at B, and the default
/// instance stays
/// Clause: 5.6.13.4, 4.3.6.2, 4.5.5, 6.21.3.1
#[gtest]
#[tokio::test]
async fn n_fed_tmp_9902_a_dataset_id_with_query_delimiters_deletes_only_that_dataset_at_the_peer() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let dataset = namespace.dataset_id("Dataset", "a+b&deleteAll=true")?;
    let evolution = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", Property::builder(42).observed_at("2021-01-01T00:00:00Z".parse()?))
        .property(
            "speed",
            Property::builder(43).dataset_id(dataset.clone()).observed_at("2021-01-01T00:00:00Z".parse()?),
        )
        .build()?;
    broker_b
        .temporal()
        .create_or_update(&evolution)
        .locality(Locality::Local)
        .send()
        .await?
        .created()?;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type).with_id(vehicle_id.clone())])
            .build()?])
        .mode(RegistrationMode::Redirect)
        .operations([DistributedOperation::DeleteAttrsTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);

    broker
        .temporal()
        .delete_attribute(&vehicle_id, &"speed".parse::<AttributeName>()?)
        .instances(InstanceSelection::Dataset(&dataset))
        .send()
        .await?;
    let held = broker_b
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&vehicle_id)
        .locality(Locality::Local)
        .send()
        .await?;
    expect_that!(
        held.body(),
        has_evolution(
            "speed",
            elements_are![all!(any_attribute().value(42), not(any_attribute().with_member(Member::DatasetId)))]
        )
    );
    Ok(())
}
