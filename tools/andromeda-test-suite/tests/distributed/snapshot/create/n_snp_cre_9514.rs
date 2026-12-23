//! A temporal capture keeps the last n instances where neither holder answers lastN in one page.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    broker_role::BrokerRole,
    captured_rooms::capture,
    cleanup::Cleanup,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    peer_role::PeerRole,
    room_readings::Room,
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::temporal_query::{self, TemporalQuery},
    snapshot::QueryDocument,
};
use std::num::NonZeroU64;

/// The temperatures each broker holds of the Room, more than the 1,000 one answer holds of an Attribute.
const HELD_BY_EACH: u32 = 1_100;

/// Pins: of a Room whose temperatures 0 to 2199 are observed a second apart, the even ones held by broker A and the odd
/// ones by the peer broker B, a Snapshot whose one temporal query has `lastN` 1500 holds 1,500, the least of them 700
/// and the greatest 2199
/// Clause: 5.16.1.4, 5.7.4.4, 5.2.21, 6.3.10
#[gtest]
#[tokio::test]
async fn n_snp_cre_9514_a_temporal_capture_keeps_the_last_n_instances_past_the_page_of_every_holder() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    for (holder, first) in [(&broker, 0), (&broker_b, 1)] {
        let start = TemporalEntity::builder().id(room.id.clone()).entity_type(room.entity_type.clone());
        let evolution = (0..HELD_BY_EACH).try_fold(start, |builder, index| -> Result<_> {
            let second = 2 * index + first;
            let observed = format!("2026-11-06T08:{:02}:{:02}Z", second / 60, second % 60).parse()?;
            Ok(builder.property("temperature", Property::builder(i64::from(second)).observed_at(observed)))
        })?;
        holder.temporal().create_or_update(&evolution.build()?).send().await?.created()?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let last = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?).with_last_n(NonZeroU64::new(1_500).or_fail()?);
    let snapshot_id = capture(
        &broker,
        &namespace,
        [QueryDocument::temporal_builder(last).entities([room.entity_type.as_str()]).build()?],
    )
    .await?;
    let day = temporal_query::between("2026-11-06T00:00:00Z".parse()?, "2026-11-07T00:00:00Z".parse()?);
    let reader = broker.with_accept(Accept::any());
    let captured = reader
        .on_snapshot(&snapshot_id)
        .temporal()
        .query_aggregated(day.aggregation_methods([AggregationMethod::TotalCount, AggregationMethod::Min, AggregationMethod::Max]))
        .entity_type(&room.entity_type)
        .send()
        .await?;
    expect_that!(captured.items(), len(eq(1)));
    for (method, value) in [
        (AggregationMethod::TotalCount, 1_500),
        (AggregationMethod::Min, 700),
        (AggregationMethod::Max, 2_199),
    ] {
        expect_that!(
            captured.items().first().or_fail()?,
            has_aggregate("temperature", method, all!(len(eq(1)), nth(0, period().value(value)))),
            "{method:?}"
        );
    }
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
