//! An instance the lastN of one temporal query leaves out is stored when another one retrieves it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{http::headers::Accept, query::temporal_query::TemporalQuery, snapshot::QueryDocument};
use std::num::NonZeroU64;

/// Pins: of a Room whose temperatures of 8 and 10 broker A holds and whose 9 and 12 broker B holds, each observed at its
/// hour, a Snapshot whose first temporal query has `lastN` 1 and whose second has none and ends at 09:30 holds 8, 9 and
/// 12, and so does the Snapshot with the two queries in the other order: the 8 and the 9 the first leaves out are
/// results of the second, and the 10 is a result of neither
/// Clause: 5.16.1.4, 5.2.41, 5.7.4.4, 5.2.21
#[gtest]
#[tokio::test]
async fn n_snp_cre_9511_each_temporal_query_of_a_snapshot_keeps_its_own_last_n_instances() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let last = window.clone().with_last_n(NonZeroU64::MIN);
    let morning = TemporalQuery::between("2026-11-06T00:00:00Z".parse()?, "2026-11-06T09:30:00Z".parse()?);
    for queries in [[last.clone(), morning.clone()], [morning, last]] {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        room.hold(&broker, &[Reading::new("temperature", 8, 8), Reading::new("temperature", 10, 10)])
            .await?;
        room.hold(&broker_b, &[Reading::new("temperature", 9, 9), Reading::new("temperature", 12, 12)])
            .await?;
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let documents = queries
            .iter()
            .map(|query| Ok(QueryDocument::temporal_builder(query.clone()).entities([room.entity_type.as_str()]).build()?))
            .collect::<Result<Vec<_>>>()?;
        let snapshot_id = capture(&broker, &namespace, documents).await?;
        let reader = broker.with_accept(Accept::any());
        expect_that!(
            values(reader.on_snapshot(&snapshot_id).temporal(), &room.entity_type, "temperature", window.clone()).await?,
            elements_are![eq(&(room.id.clone(), vec![8, 9, 12]))],
            "{queries:?}"
        );
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
