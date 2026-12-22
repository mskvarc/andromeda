//! Only the attributes the projection keeps decide where an aggregated answer is cut.

use andromeda_test_suite::{
    aggregated_answer::read,
    aggregation_matcher::has_aggregate,
    broker,
    followed_link,
    link_header::link_target,
    namespace::Namespace,
    outcome::Upserted,
    projected_rooms::{Lists, hourly, members},
};
use googletest::prelude::*;
use http::{
    HeaderValue,
    StatusCode,
    header::{ACCEPT, CONTENT_RANGE},
};
use ngsi_ld::{
    http::headers::{Accept, ContentRange, ContentRangeSize, Link, RelationType},
    model::{
        NgsiLdMediaType,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
};

/// Pins: over a Room holding humidity in 40 consecutive hours and temperature in the first 2, aggregated per hour,
/// pick=id,type,temperature answers 200 with both temperature periods, no `Content-Range` and no `Link` to a next page,
/// and pick=id,type,humidity answers 206 with the first 19 humidity periods and a `Link` whose next page keeps the pick
/// Clause: 6.3.10, 5.7.3.5, 4.21, 4.5.19
/// Recorded: Andromeda configuration, not v1.9.1: the base stack answers at most 19 periods per attribute, and clause
/// 6.3.10 leaves the limit to the implementation
#[gtest]
#[tokio::test]
async fn o_tmp_agg_9058_only_the_kept_attributes_decide_where_an_aggregated_answer_is_cut() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_id = namespace.urn("Room", 1)?;
    let hour = |offset: i64| format!("2026-11-0{}T{:02}:00:00Z", 6 + offset / 24, offset % 24).parse();
    let mut evolution = TemporalEntity::builder().id(room_id.clone()).entity_type(namespace.entity_type("Room")?);
    for offset in 0..40 {
        evolution = evolution.property("humidity", Property::builder(offset).observed_at(hour(offset)?));
    }
    for offset in 0..2 {
        evolution = evolution.property("temperature", Property::builder(offset).observed_at(hour(offset)?));
    }
    broker.temporal().create_or_update(&evolution.build()?).send().await?.created()?;
    let headed = broker.with_heads().with_accept(Accept::new(NgsiLdMediaType::Json));
    let whole = headed
        .temporal()
        .retrieve_projected_aggregated(&room_id)
        .selection(hourly(AggregationMethod::Max)?)
        .maybe_pick(Lists::picking("id,type,temperature")?.pick)
        .send()
        .await?;
    expect_that!(whole.status, eq(StatusCode::OK));
    expect_that!(whole.head.headers().get(CONTENT_RANGE), none());
    expect_that!(link_target(whole.head.headers(), &RelationType::Next)?, none());
    expect_that!(members(whole.outcome.body()), elements_are![eq(&"id"), eq(&"type"), eq(&"temperature")]);
    expect_that!(whole.outcome.body(), has_aggregate("temperature", AggregationMethod::Max, len(eq(2))));
    let cut = headed
        .temporal()
        .retrieve_projected_aggregated(&room_id)
        .selection(hourly(AggregationMethod::Max)?)
        .maybe_pick(Lists::picking("id,type,humidity")?.pick)
        .send()
        .await?;
    expect_that!(cut.status, eq(StatusCode::PARTIAL_CONTENT));
    expect_that!(
        cut.head.typed::<ContentRange>().valid(),
        some(eq(&ContentRange::try_new(hour(0)?, hour(19)?, ContentRangeSize::Unknown)?))
    );
    expect_that!(members(cut.outcome.body()), elements_are![eq(&"id"), eq(&"type"), eq(&"humidity")]);
    expect_that!(cut.outcome.body(), has_aggregate("humidity", AggregationMethod::Max, len(eq(19))));
    let link = cut.head.typed::<Link>().into_valid().or_fail()?;
    let request = followed_link::request(&broker, &link, &RelationType::Next)?.append_header(ACCEPT, HeaderValue::from_static("application/json"));
    let next = read(&broker.send_unchecked(request).await?)?;
    expect_that!(next.attributes.keys().map(AsRef::as_ref).collect::<Vec<&str>>(), elements_are![eq(&"humidity")]);
    expect_that!(&next, has_aggregate("humidity", AggregationMethod::Max, len(eq(19))));
    Ok(())
}
