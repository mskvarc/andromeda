//! A replaced version of an instance decides nothing about the instances of another Attribute.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    listed_and_counted::queried_and_counted,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::model::{InstanceId, Property, evolution::TemporalEntity};

/// Pins: broker A holds the temperatures 1 and 9 of a Room and the brand Audi of 08:00 under an `instanceId` broker B
/// holds as BMW of 12:00. Under `splitEntities` Query Temporal Evolution with `temperature>5|brand=="Audi"` lists the 9
/// alone and counts one, since the brand of the Room is a BMW, and with `temperature>5|brand=="BMW"` lists and counts
/// both
/// Clause: 5.7.4.4, 4.5.5.3
/// Recorded: clause 5.7.4.4 applies the filters after the parts are aggregated, and in the aggregated Entity the later
/// version of an instance stands by clause 4.5.5.3
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7605_a_replaced_version_keeps_no_instance_of_another_attribute() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let brand = namespace.urn_text("instance", 1).parse::<InstanceId>()?;
    let evolution = || TemporalEntity::builder().id(room.id.clone()).entity_type(room.entity_type.clone());
    let here = evolution()
        .property("temperature", Property::builder(1).observed_at("2026-11-06T08:00:00Z".parse()?))
        .property("temperature", Property::builder(9).observed_at("2026-11-06T09:00:00Z".parse()?))
        .identified("brand", brand.clone(), Property::builder("Audi").observed_at("2026-11-06T08:00:00Z".parse()?))
        .build()?;
    let there = evolution()
        .identified("brand", brand, Property::builder("BMW").observed_at("2026-11-06T12:00:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&here).send().await?;
    broker_b.temporal().create_or_update(&there).send().await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);

    for (filter, listed) in [("temperature>5|brand==\"Audi\"", &[9][..]), ("temperature>5|brand==\"BMW\"", &[1, 9])] {
        let parameters = [WINDOW.as_slice(), &[("q", filter), ("splitEntities", "true")]].concat();
        expect_that!(queried_and_counted(&broker, &room, &parameters).await?, eq(listed), "{filter}");
    }
    Ok(())
}
