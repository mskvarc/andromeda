//! A part whose source refuses the aggregate over an Attribute the client leaves out is still aggregated.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::Lists,
    shared_averages::{AskedAverage, expect_average, mixing_units, rooms_at, temperature_at},
};
use googletest::prelude::*;

/// Pins: over a Room broker A holds with temperature 27 and broker B with temperature 21 and a load recorded in two unit
/// codes within the hour, Retrieve and Query as `aggregatedValues` avg answer a temperature average of 24 without a
/// warning under pick=id,type,temperature and under omit=load
/// Clause: 5.7.3.4, 5.7.4.4, 5.7.4.5, 4.21, 4.5.19
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7473_a_part_refused_over_a_left_out_attribute_is_still_aggregated() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    broker
        .temporal()
        .create_or_update(&temperature_at(&room_id, &room_type, 30, 27)?)
        .send()
        .await?
        .created()?;
    broker_b
        .temporal()
        .create_or_update(&mixing_units(&room_id, &room_type, 21)?)
        .send()
        .await?
        .created()?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for lists in [Lists::picking("id,type,temperature")?, Lists::omitting("load")?] {
        expect_average(&broker, (&room_id, &room_type), &AskedAverage::under(lists), "temperature", 24).await?;
    }
    Ok(())
}
