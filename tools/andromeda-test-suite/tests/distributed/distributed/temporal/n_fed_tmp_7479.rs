//! The aggregate of a history longer than a page is over all of it when the request names no window.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    peer_role::PeerRole,
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::temporal_query::DefaultRange,
};

/// Pins: Retrieve Temporal Evolution of an Entity as `aggregatedValues` sum and `totalCount` with no `timerel`, over a Room
/// broker A holds one temperature 1000 of and broker B 250 temperatures of 1, answers one period counting 251 instances
/// and summing to 1250: a source's history is read past its page of 100 instances
/// Recorded: Andromeda configuration, not v1.9.1: `temporal.query.default_last_n` is 100
/// Clause: 5.7.3.4, 6.3.10, 4.5.19, Table 6.19.3.1-1
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7479_an_aggregate_with_no_window_is_over_the_whole_history_of_its_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let rooms = |first: u32, last: u32, temperature: i64| -> Result<_> {
        let mut room = TemporalEntity::builder().id(room_id.clone()).entity_type(room_type.clone());
        for second in first..last {
            let observed = format!("2026-11-06T08:{:02}:{:02}Z", second / 60, second % 60);
            room = room.property("temperature", Property::builder(temperature).observed_at(observed.parse()?));
        }
        Ok(room.build()?)
    };
    broker.temporal().create_or_update(&rooms(600, 601, 1000)?).send().await?.created()?;
    broker_b.temporal().create_or_update(&rooms(0, 250, 1)?).send().await?.created()?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let retrieved = broker
        .with_accept(Accept::any())
        .temporal()
        .retrieve_aggregated(&room_id)
        .selection(DefaultRange::default().with_aggregation_methods("sum,totalCount".parse()?))
        .send()
        .await?;
    for (method, value) in [(AggregationMethod::Sum, 1250), (AggregationMethod::TotalCount, 251)] {
        expect_that!(
            retrieved.body(),
            has_aggregate("temperature", method, all!(len(eq(1)), nth(0, period().value(value))))
        );
    }
    Ok(())
}
