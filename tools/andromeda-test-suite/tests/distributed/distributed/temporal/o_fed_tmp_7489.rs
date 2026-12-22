//! An entity one broker alone holds in two unit codes refuses the aggregate, whichever broker holds it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    refused_aggregate::expect_refused,
    shared_averages::{AskedAverage, mixing_units, rooms_at, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::model::evolution::AggregationMethod;

/// Pins: with broker B registered at broker A for the Rooms, and holding one with a load recorded in two unit codes within
/// the hour and another that can be aggregated, Retrieve of the first and Query of both, by GET and by POST, at broker A as
/// `aggregatedValues` avg without a list answer 400 `BadRequestData` naming load, KGM and GRM, and so they do when broker A
/// alone holds the first
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.19
/// Recorded: a source judges its own part and answers 400, which clause 6.3.17 would have the broker report in an
/// `NGSILD-Warning`; Andromeda asks the source for its instances and judges the merged Entity, as it does its own
#[gtest]
#[tokio::test]
async fn o_fed_tmp_7489_an_entity_one_broker_holds_in_two_unit_codes_refuses_the_aggregate() -> Result<()> {
    for holder in [BrokerRole::B, BrokerRole::Front] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let room_id = namespace.urn("Room", 1)?;
        let room_type = namespace.entity_type("Room")?;
        broker::client(holder)?
            .temporal()
            .create_or_update(&mixing_units(&room_id, &room_type, 21)?)
            .send()
            .await?
            .created()?;
        let other = temperature_at(&namespace.urn("Room", 2)?, &room_type, 0, 25)?;
        broker::client(BrokerRole::B)?.temporal().create_or_update(&other).send().await?.created()?;
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        expect_refused(
            &broker,
            (&room_id, &room_type),
            &AskedAverage::default(),
            AggregationMethod::Avg,
            &["load", "KGM", "GRM"],
        )
        .await?;
    }
    Ok(())
}
