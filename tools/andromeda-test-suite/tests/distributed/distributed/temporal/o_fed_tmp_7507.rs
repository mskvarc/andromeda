//! The last n instances of a Room are judged alike whether one broker holds them or two.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    last_n_averages::{expect_last_average, levels},
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::model::Value;

/// Pins: over a Room whose level the broker holds as a String at 07:00 and broker B as 5 at 08:00, Retrieve and Query by GET
/// and by POST as `aggregatedValues` avg with attrs=level answer 5 under `lastN` 1 and refuse with 400 `InvalidRequest`
/// under `lastN` 2, whose instances hold the String, and so they do where broker B holds both and where the broker does
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.5, Table 4.5.19.1-1
/// Recorded: clause 5.7.4.4 does not say whether an instance older than the last n counts for the eligibility of its
/// Attribute; Andromeda judges the instances the representation aggregates, wherever they are held
#[gtest]
#[tokio::test]
async fn o_fed_tmp_7507_an_older_string_refuses_no_last_average_wherever_it_is_held() -> Result<()> {
    let (unknown, five) = (|| (Value::from("unknown"), 7), || (Value::from(5), 8));
    for (here, there) in [
        (vec![unknown()], vec![five()]),
        (Vec::new(), vec![unknown(), five()]),
        (vec![unknown(), five()], Vec::new()),
    ] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let broker_b = broker::client(BrokerRole::B)?;
        let room_id = namespace.urn("Room", 1)?;
        let room_type = namespace.entity_type("Room")?;
        for (holder, readings) in [(&broker, here), (&broker_b, there)] {
            if !readings.is_empty() {
                let evolution = levels(&room_id, &room_type, readings)?;
                holder.temporal().create_or_update(&evolution).send().await?.created()?;
            }
        }
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        for (last_n, average) in [(1, Some(5)), (2, None)] {
            expect_last_average(&broker, (&room_id, &room_type), last_n, average).await?;
        }
    }
    Ok(())
}
