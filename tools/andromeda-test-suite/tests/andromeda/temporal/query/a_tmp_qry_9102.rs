//! A temporal query page whose streams are cut keeps the instants of its common cut in every direction and window.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    evolution_matcher::has_evolution,
    namespace::Namespace,
    outcome::Upserted,
    paged_history::{has_range, series, stamp},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::{Accept, ContentRange, ContentRangeSize},
    model::{EntityId, NgsiLdMediaType, Output, evolution::TemporalEntity},
    query::temporal_query,
};
use std::ops::RangeInclusive;

/// The `lastN` every backward page asks for: above the front broker's `max_last_n` of 1000, so each stream is read
/// backwards 1000 instances deep.
const LAST_N: u64 = 1010;

/// The `speed` instances of one minute each the Entity holds, each valued its minute (see [`stamp`]).
fn minutes(minutes: RangeInclusive<i32>) -> Vec<(i32, u32)> {
    minutes.map(|minute| (minute, minute.unsigned_abs())).collect()
}

/// The Entity `id` of `items` holds the `speed` instances valued `kept` and no other: a page keeps a run of successive
/// minutes of a stream, so its size and both of its ends name it.
fn holds(items: &[TemporalEntity<Output>], id: &EntityId, kept: RangeInclusive<i32>) -> Result<()> {
    let entity = items.iter().find(|item| &item.id == id).or_fail()?;
    verify_that!(entity, has_evolution("speed", len(eq(kept.clone().count()))))?;
    verify_that!(entity, has_evolution("speed", contains(any_attribute().value(*kept.start()))))?;
    verify_that!(entity, has_evolution("speed", contains(any_attribute().value(*kept.end()))))
}

/// Pins: Query Temporal Evolution of Entities over two Entities whose `speed` is observed once a minute from
/// 2024-01-01T00:00:00Z, the first at minutes 0 to 1009 and the second at minutes 5 to 1019, answers 206 at the common
/// cut of their streams: with `lastN` 1010 after 2024-01-01T00:00:00Z, minutes 20 to 1009 and 20 to 1019 with the
/// `Content-Range` 2024-01-01T16:59:00Z to 2024-01-01T00:20:00Z of size 1010; with `lastN` 1010 before
/// 2024-01-02T09:20:00Z, the same instances with the `Content-Range` 2024-01-02T09:20:00Z to 2024-01-01T00:20:00Z of
/// size 1010; without `lastN` before 2024-01-02T09:20:00Z, minutes 0 to 99 and 5 to 99 with the `Content-Range`
/// 2024-01-01T00:00:00Z to 2024-01-01T01:39:00Z of unknown size; and without `lastN` between 2024-01-01T00:00:00Z and
/// 2024-01-02T09:20:00Z, minutes 0 to 100 and 5 to 100 with the `Content-Range` 2024-01-01T00:00:00Z to
/// 2024-01-01T01:40:00Z of unknown size
/// Clause: 4.11, 5.7.4, 6.3.10
/// Recorded: Andromeda configuration, not v1.9.1: the front broker answers at most 100 instances per attribute without
/// lastN and at most 1000 with it, reading a larger lastN backwards (clause 6.3.10 leaves both to the implementation),
/// so the backward pages cut the first Entity at minute 10 and the second at minute 20, and the forward pages at minutes
/// 99 and 104, or 100 and 104 when the first Entity's instance on the inclusive lower bound of `between` (clause 4.11)
/// goes uncounted
#[gtest]
#[tokio::test]
async fn a_tmp_qry_9102_a_cut_temporal_query_page_keeps_the_instants_of_its_common_cut_in_every_direction_and_window() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let series_type = namespace.entity_type("PagedSeries")?;
    let first = series(&namespace, "first", &minutes(0..=1009), &[])?;
    let first_id = first.id.clone();
    broker.temporal().create_or_update(&first).send().await?.created()?;
    let second = series(&namespace, "second", &minutes(5..=1019), &[])?;
    let second_id = second.id.clone();
    broker.temporal().create_or_update(&second).send().await?.created()?;
    let json = broker.with_heads().with_accept(Accept::new(NgsiLdMediaType::Json));
    let last_n = ContentRangeSize::LastN(LAST_N.try_into()?);

    let backward_after = json
        .temporal()
        .query(temporal_query::after(stamp(0)?).last_n(LAST_N))
        .entity_type(&series_type)
        .send()
        .await?;
    expect_that!(backward_after.status, eq(StatusCode::PARTIAL_CONTENT));
    expect_that!(
        backward_after.head.typed::<ContentRange>().valid(),
        some(has_range(stamp(1019)?, stamp(20)?, last_n))
    );
    holds(backward_after.outcome.items(), &first_id, 20..=1009)?;
    holds(backward_after.outcome.items(), &second_id, 20..=1019)?;

    let backward_before = json
        .temporal()
        .query(temporal_query::before(stamp(2000)?).last_n(LAST_N))
        .entity_type(&series_type)
        .send()
        .await?;
    expect_that!(backward_before.status, eq(StatusCode::PARTIAL_CONTENT));
    expect_that!(
        backward_before.head.typed::<ContentRange>().valid(),
        some(has_range(stamp(2000)?, stamp(20)?, last_n))
    );
    holds(backward_before.outcome.items(), &first_id, 20..=1009)?;
    holds(backward_before.outcome.items(), &second_id, 20..=1019)?;

    let forward_before = json
        .temporal()
        .query(temporal_query::before(stamp(2000)?))
        .entity_type(&series_type)
        .send()
        .await?;
    expect_that!(forward_before.status, eq(StatusCode::PARTIAL_CONTENT));
    expect_that!(
        forward_before.head.typed::<ContentRange>().valid(),
        some(has_range(stamp(0)?, stamp(99)?, ContentRangeSize::Unknown))
    );
    holds(forward_before.outcome.items(), &first_id, 0..=99)?;
    holds(forward_before.outcome.items(), &second_id, 5..=99)?;

    let forward_between = json
        .temporal()
        .query(temporal_query::between(stamp(0)?, stamp(2000)?))
        .entity_type(&series_type)
        .send()
        .await?;
    expect_that!(forward_between.status, eq(StatusCode::PARTIAL_CONTENT));
    expect_that!(
        forward_between.head.typed::<ContentRange>().valid(),
        some(has_range(stamp(0)?, stamp(100)?, ContentRangeSize::Unknown))
    );
    holds(forward_between.outcome.items(), &first_id, 0..=100)?;
    holds(forward_between.outcome.items(), &second_id, 5..=100)?;
    Ok(())
}
