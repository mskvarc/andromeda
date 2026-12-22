//! An Attribute this broker never met is aggregated by the first read that names it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::Lists,
    shared_averages::{AskedAverage, expect_average, rooms_at, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::model::{Property, evolution::TemporalEntity};

/// Pins: over a Room the broker holds with a temperature alone and broker B with an Attribute of a name new to the broker,
/// valued 5, Retrieve as `aggregatedValues` avg, the first read to name it, and Query after it answer its average 5
/// without a warning, under attrs and under pick alike
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.5, 4.5.19
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7500_an_attribute_new_to_the_broker_is_aggregated_by_the_first_read_naming_it() -> Result<()> {
    for picking in [false, true] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let broker_b = broker::client(BrokerRole::B)?;
        let room_id = namespace.urn("Room", 1)?;
        let room_type = namespace.entity_type("Room")?;
        let level = namespace.attribute("level")?.to_string();
        broker
            .temporal()
            .create_or_update(&temperature_at(&room_id, &room_type, 0, 27)?)
            .send()
            .await?
            .created()?;
        let levelled = TemporalEntity::builder()
            .id(room_id.clone())
            .entity_type(room_type.clone())
            .property(level.as_str(), Property::builder(5).observed_at("2026-11-06T08:30:00Z".parse()?))
            .build()?;
        broker_b.temporal().create_or_update(&levelled).send().await?.created()?;
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let asked = if picking {
            AskedAverage::under(Lists::picking(&format!("id,type,{level}"))?)
        } else {
            AskedAverage::naming(vec![level.parse()?])
        };
        expect_average(&broker, (&room_id, &room_type), &asked, &level, 5).await?;
    }
    Ok(())
}
