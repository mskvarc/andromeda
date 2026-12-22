//! A query answers every entity once an attribute of mixed unit codes is left out or only counted.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    projected_rooms::{Lists, hourly},
    shared_averages::{AskedAverage, expect_average, mixing_units, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::evolution::AggregationMethod,
};

/// Pins: over two Rooms, one of them with a load recorded in two unit codes within the hour, Query as `aggregatedValues`
/// avg by GET and by POST answers both Rooms, that one with its temperature average 21, under omit=load, under
/// pick=id,type,temperature and under attrs=temperature, and so does its retrieval; as `totalCount` without a list the
/// query answers both Rooms and counts the two loads
/// Clause: 5.7.4.4, 5.7.4.5, 5.7.3.5, 4.21, 4.5.19
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9063_an_attribute_of_mixed_units_left_out_or_counted_leaves_every_entity_answered() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_type = namespace.entity_type("Room")?;
    let mixed_id = namespace.urn("Room", 2)?;
    for evolution in [
        temperature_at(&namespace.urn("Room", 1)?, &room_type, 0, 20)?,
        mixing_units(&mixed_id, &room_type, 21)?,
    ] {
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    let reading = broker.with_accept(Accept::any());
    for asked in [
        AskedAverage::under(Lists::omitting("load")?),
        AskedAverage::under(Lists::picking("id,type,temperature")?),
        AskedAverage::naming(vec!["temperature".parse()?]),
    ] {
        expect_average(&broker, (&mixed_id, &room_type), &asked, "temperature", 21).await?;
        for method in [QueryMethod::Get, QueryMethod::Post] {
            let page = reading
                .temporal()
                .query_projected_aggregated(hourly(AggregationMethod::Avg)?)
                .entity_type(&room_type)
                .maybe_pick(asked.lists.pick.clone())
                .maybe_omit(asked.lists.omit.clone())
                .maybe_attrs((!asked.attrs.is_empty()).then(|| asked.attrs.clone()))
                .method(method)
                .send()
                .await?;
            expect_that!(page.items(), len(eq(2)), "by {method:?} under {asked:?}");
        }
    }
    let counted = reading
        .temporal()
        .query_aggregated(hourly(AggregationMethod::TotalCount)?)
        .entity_type(&room_type)
        .send()
        .await?;
    expect_that!(counted.items(), len(eq(2)));
    let mixed = counted.items().iter().find(|room| room.id == mixed_id).or_fail()?;
    expect_that!(
        mixed,
        has_aggregate("load", AggregationMethod::TotalCount, all!(len(eq(1)), nth(0, period().value(2))))
    );
    Ok(())
}
