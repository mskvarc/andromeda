//! The filters of a split query read what a source holds of current state in every dataset.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::{has_attribute, lacks_attribute},
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, Property},
    query::{EntitySplitting, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: Query Entities under `splitEntities` with attrs=temperature, the `datasetId` a and q=humidity==40 answers Room
/// 1, whose temperatures of 20 by default and 21 in a and humidity of 40 broker B holds, with the 21 alone; Room 2, whose
/// temperature of 22 in a broker A holds and whose humidity of 40 broker B does, with the 22; and Room 3, whose
/// temperature broker B holds by default alone, without one
/// Clause: 5.7.2.4, 4.5.5
/// Recorded: the filters are removed before forwarding and applied to the aggregated entities, and the Attribute
/// instances of the named datasets are kept afterwards, which leaves out an Attribute and never the entity
#[gtest]
#[tokio::test]
async fn n_fed_qry_9403_the_filters_of_a_split_query_read_every_dataset_of_a_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_type = namespace.entity_type("Room")?;
    let dataset = namespace.dataset_id("Dataset", "a")?;
    let room = |number: u32| -> Result<_> { Ok(Entity::builder().id(namespace.urn("Room", number)?).entity_type(room_type.clone())) };
    let within = |temperature: i64| Property::builder(temperature).dataset_id(dataset.clone());
    for (holder, held) in [
        (
            &broker_b,
            room(1)?
                .property("temperature", 20)
                .property("temperature", within(21))
                .property("humidity", 40),
        ),
        (&broker, room(2)?.property("temperature", within(22))),
        (&broker_b, room(2)?.property("humidity", 40)),
        (&broker_b, room(3)?.property("temperature", 23).property("humidity", 40)),
    ] {
        holder.entities().create(&held.build()?).send().await?.done()?;
    }
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let page = broker
        .with_accept(Accept::any())
        .entities()
        .query()
        .entity_type(&room_type)
        .attrs(vec!["temperature"])
        .dataset_ids(vec![dataset.clone()])
        .q(q::attr("humidity").eq(40))
        .split_entities(EntitySplitting::Split)
        .send()
        .await?;
    let reading = |temperature: i64| any_attribute().value(temperature).with_dataset_id(dataset.clone());
    expect_that!(
        page.items(),
        elements_are![
            all!(has_id(&namespace.urn("Room", 1)?), has_attribute("temperature", reading(21))),
            all!(has_id(&namespace.urn("Room", 2)?), has_attribute("temperature", reading(22))),
            all!(has_id(&namespace.urn("Room", 3)?), lacks_attribute("temperature")),
        ]
    );
    expect_that!(page.items(), each(lacks_attribute("humidity")));
    Ok(())
}
