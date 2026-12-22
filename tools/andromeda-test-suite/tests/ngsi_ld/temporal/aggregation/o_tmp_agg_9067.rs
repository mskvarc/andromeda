//! An attribute no method obtains a value for is paged by its periods.

use andromeda_test_suite::{
    aggregated_answer::read,
    aggregation_matcher::has_aggregate,
    broker,
    followed_link,
    namespace::Namespace,
    outcome::Upserted,
    projected_rooms::hourly,
};
use googletest::prelude::*;
use http::{
    HeaderValue,
    StatusCode,
    header::{ACCEPT, CONTENT_RANGE, LINK},
};
use ngsi_ld::{
    http::headers::{Accept, ContentRange, ContentRangeSize, Link, RelationType},
    model::{
        NgsiLdMediaType,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
};

/// Pins: over a Room whose only attribute is a String observed in 30 consecutive hours, Retrieve as `aggregatedValues`
/// avg per hour answers 206 with the attribute, an empty avg and a `Content-Range` ending at 19:00, and a `Link` whose
/// next page answers 200 with the attribute and an empty avg
/// Clause: 4.5.0, 4.5.19, 5.7.3.4, 6.3.10
/// Recorded: Andromeda configuration, not v1.9.1: the base stack answers at most 19 periods per attribute, those no
/// method obtains a value for counted among them
#[gtest]
#[tokio::test]
async fn o_tmp_agg_9067_an_attribute_no_method_obtains_a_value_for_is_paged_by_its_periods() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_id = namespace.urn("Room", 1)?;
    let mut evolution = TemporalEntity::builder().id(room_id.clone()).entity_type(namespace.entity_type("Room")?);
    for hour in 0..30 {
        let observed = format!("2026-11-0{}T{:02}:00:00Z", 6 + hour / 24, hour % 24);
        evolution = evolution.property("name", Property::builder("Lab").observed_at(observed.parse()?));
    }
    broker.temporal().create_or_update(&evolution.build()?).send().await?.created()?;
    let valueless = || has_aggregate("name", AggregationMethod::Avg, len(eq(0)));
    let first = broker
        .with_heads()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve_aggregated(&room_id)
        .selection(hourly(AggregationMethod::Avg)?)
        .send()
        .await?;
    expect_that!(first.status, eq(StatusCode::PARTIAL_CONTENT));
    expect_that!(
        first.head.typed::<ContentRange>().valid(),
        some(eq(&ContentRange::try_new(
            "2026-11-06T00:00:00Z".parse()?,
            "2026-11-06T19:00:00Z".parse()?,
            ContentRangeSize::Unknown
        )?))
    );
    expect_that!(first.outcome.body(), valueless());
    let link = first.head.typed::<Link>().into_valid().or_fail()?;
    let request = followed_link::request(&broker, &link, &RelationType::Next)?.append_header(ACCEPT, HeaderValue::from_static("application/ld+json"));
    let second = broker.send_unchecked(request).await?;
    expect_that!(second.status(), eq(StatusCode::OK));
    expect_that!(second.headers().get(CONTENT_RANGE), none());
    expect_that!(second.headers().get(LINK), none());
    expect_that!(&read(&second)?, valueless());
    Ok(())
}
