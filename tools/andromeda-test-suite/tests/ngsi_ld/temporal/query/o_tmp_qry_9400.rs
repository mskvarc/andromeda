//! Only the attributes the projection keeps decide where a queried history is cut.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Upserted, projected_rooms::Lists};
use googletest::prelude::*;
use http::{StatusCode, header::CONTENT_RANGE};
use ngsi_ld::{
    http::headers::Accept,
    model::{NgsiLdMediaType, Property, evolution::TemporalEntity},
    query::temporal_query,
};

/// Pins: Query Temporal Evolution of Entities over a Room holding 25 humidity instances and 2 temperature instances
/// answers 206 under pick=id,type,humidity, and 200 with both temperature instances and no `Content-Range` under
/// pick=id,type,temperature, in the normalized representation
/// Clause: 6.3.10, 5.7.4.5, 4.21
/// Recorded: Andromeda configuration, not v1.9.1: the base stack answers at most 19 instances per attribute, and clause
/// 6.3.10 leaves the limit to the implementation
#[gtest]
#[tokio::test]
async fn o_tmp_qry_9400_only_the_kept_attributes_decide_where_a_queried_history_is_cut() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let mut evolution = TemporalEntity::builder().id(room_id.clone()).entity_type(room_type.clone());
    for (attribute, count) in [("humidity", 25), ("temperature", 2)] {
        for minute in 0..count {
            evolution = evolution.property(
                attribute,
                Property::builder(minute).observed_at(format!("2026-11-06T08:{minute:02}:00Z").parse()?),
            );
        }
    }
    broker.temporal().create_or_update(&evolution.build()?).send().await?.created()?;
    let headed = broker.with_heads().with_accept(Accept::new(NgsiLdMediaType::Json));
    let window = || -> Result<_> { Ok(temporal_query::after("2026-11-06T00:00:00Z".parse()?)) };
    let picking = async |members: &str| {
        headed
            .temporal()
            .query_projected(window()?)
            .entity_type(&room_type)
            .maybe_pick(Lists::picking(members)?.pick)
            .send()
            .await
            .or_fail()
    };
    let cut = picking("id,type,humidity").await?;
    expect_that!(cut.status, eq(StatusCode::PARTIAL_CONTENT));
    expect_that!(cut.head.headers().get(CONTENT_RANGE), some(anything()));
    let whole = picking("id,type,temperature").await?;
    expect_that!(whole.status, eq(StatusCode::OK));
    expect_that!(whole.head.headers().get(CONTENT_RANGE), none());
    expect_that!(whole.outcome.items(), len(eq(1)));
    let kept = whole.outcome.items().first().or_fail()?;
    let names: Vec<&str> = kept.attributes.iter().map(|(name, _)| name.as_ref()).collect();
    expect_that!(names, elements_are![eq(&"temperature")]);
    Ok(())
}
