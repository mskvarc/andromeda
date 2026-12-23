//! A long history written with the instanceId of every instance is held whole.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    room_readings::Room,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        InstanceId,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::temporal_query,
};

/// How many temperatures the history holds, one a second.
const TEMPERATURES: u32 = 12_000;

/// Pins: Create or Update Temporal Evolution creates a Room whose temperature has 12,000 instances, each with an
/// `instanceId` of the client's own, and writes the same history again. Both writes succeed, and `totalCount` is 12,000
/// Clause: 4.5.2.2, 4.5.7, 5.6.11.4, 4.5.19.1
#[gtest]
#[tokio::test]
async fn n_tmp_ups_9792_a_long_history_with_instance_ids_is_written_and_replaced() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let start = TemporalEntity::builder().id(room.id.clone()).entity_type(room.entity_type.clone());
    let history = (0..TEMPERATURES)
        .try_fold(start, |history, second| -> Result<_> {
            let observed_at = format!("2026-11-06T{:02}:{:02}:{:02}Z", second / 3_600, second / 60 % 60, second % 60);
            let temperature = Property::builder(i64::from(second)).observed_at(observed_at.parse()?);
            let instance_id = namespace.urn_text("instance", second).parse::<InstanceId>()?;
            Ok(history.identified("temperature", instance_id, temperature))
        })?
        .build()?;
    broker.temporal().create_or_update(&history).send().await?.created()?;
    broker.temporal().create_or_update(&history).send().await?;

    let since = temporal_query::after("2026-11-06T00:00:00Z".parse()?);
    let counted = broker
        .temporal()
        .query_aggregated(since.aggregation_methods([AggregationMethod::TotalCount]))
        .entity_type(&room.entity_type)
        .send()
        .await?;
    verify_that!(
        counted.items(),
        elements_are![has_aggregate(
            "temperature",
            AggregationMethod::TotalCount,
            all!(len(eq(1)), nth(0, period().value(i64::from(TEMPERATURES))))
        )]
    )
}
