//! An Attribute one part holds is judged by that part alone.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::Lists,
    refused_aggregate::expect_ineligible,
    shared_averages::{AskedAverage, expect_average, rooms_at, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::model::{
    Property,
    evolution::{AggregationMethod, TemporalEntity},
};

/// Pins: over a Room the broker holds with a temperature of 27 alone and broker B with the String name Lab alone, Retrieve
/// and Query as `aggregatedValues` avg answer the temperature average 27 without a warning under attrs=temperature and
/// under pick=id,type,temperature, and 400 `InvalidRequest` naming name and avg under attrs=name and pick=id,type,name
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.5, 4.5.19.1
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7499_an_attribute_one_part_holds_is_judged_by_that_part_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    broker
        .temporal()
        .create_or_update(&temperature_at(&room_id, &room_type, 0, 27)?)
        .send()
        .await?
        .created()?;
    let named = TemporalEntity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("name", Property::builder("Lab").observed_at("2026-11-06T08:00:00Z".parse()?))
        .build()?;
    broker_b.temporal().create_or_update(&named).send().await?.created()?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for asked in [
        AskedAverage::naming(vec!["temperature".parse()?]),
        AskedAverage::under(Lists::picking("id,type,temperature")?),
    ] {
        expect_average(&broker, (&room_id, &room_type), &asked, "temperature", 27).await?;
    }
    for asked in [
        AskedAverage::naming(vec!["name".parse()?]),
        AskedAverage::under(Lists::picking("id,type,name")?),
    ] {
        expect_ineligible(&broker, (&room_id, &room_type), &asked, AggregationMethod::Avg, "name").await?;
    }
    Ok(())
}
