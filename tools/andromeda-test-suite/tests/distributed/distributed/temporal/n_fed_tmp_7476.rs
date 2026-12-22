//! A refusal the broker follows up holds the source back from nothing.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    shared_averages::{AskedAverage, expect_average, rooms_at, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::model::{Property, evolution::TemporalEntity};

/// Pins: with a registration whose `cooldown` is an hour, Retrieve and Query as `aggregatedValues` avg with attrs naming a
/// temperature brokers A and B hold and a humidity broker B never recorded answer a temperature average of 24 without a
/// warning, twice over: the refusal of the aggregate is no failure the cooldown follows
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.19, 5.2.34, 6.3.17
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7476_a_followed_up_refusal_opens_no_cooldown() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let absent = namespace.attribute("humidity")?;
    let recorded_here = TemporalEntity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("temperature", Property::builder(27).observed_at("2026-11-06T08:30:00Z".parse()?))
        .property(absent.clone(), Property::builder(40).observed_at("2026-11-06T08:30:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&recorded_here).send().await?.created()?;
    broker_b
        .temporal()
        .create_or_update(&temperature_at(&room_id, &room_type, 0, 21)?)
        .send()
        .await?
        .created()?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, Some(3_600_000))?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let asked = AskedAverage::naming(vec!["temperature".parse()?, absent.as_ref().parse()?]);
    for _ in 0..2 {
        expect_average(&broker, (&room_id, &room_type), &asked, "temperature", 24).await?;
    }
    Ok(())
}
