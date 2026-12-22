//! An aggregated query counts and pages only the entities its projection leaves a member.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    outcome::Upserted,
    projected_rooms::{Lists, hourly, members, room},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{
        NgsiLdMediaType,
        Property,
        Scope,
        evolution::{AggregationMethod, ScopeInstance, TemporalEntity},
    },
};

/// Pins: Query Temporal Evolution of Entities as `aggregatedValues` over three Rooms, one of them scoped and without
/// temperature, with count and limit 1 serves two pages counted 2 of a Room with temperature alone and an empty third
/// page under pick=temperature, and an empty page counted 0 under pick=scope
/// Clause: 5.7.4.5, 4.21, 4.5.19.0, 5.5.9, 6.3.13
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9054_an_aggregated_query_counts_and_pages_only_the_entities_left_a_member() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_type = namespace.entity_type("Room")?;
    for (suffix, temperature) in [(1, 21), (3, 25)] {
        let evolution = room(&namespace.urn("Room", suffix)?, &room_type, temperature, 40)?;
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    let without = TemporalEntity::builder()
        .id(namespace.urn("Room", 2)?)
        .entity_type(room_type.clone())
        .scope(ScopeInstance::new("/Madrid".parse::<Scope>()?).with_observed_at("2026-11-06T08:00:00Z".parse()?))
        .property("humidity", Property::builder(40).observed_at("2026-11-06T08:00:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&without).send().await?.created()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let page_at = async |lists: Lists, offset: u32| {
        json.temporal()
            .query_projected_aggregated(hourly(AggregationMethod::Max)?)
            .entity_type(&room_type)
            .maybe_pick(lists.pick)
            .count(ResultsCount::Include)
            .limit(1)
            .offset(offset)
            .send()
            .await
            .or_fail()
    };
    for offset in 0..2 {
        let page = page_at(Lists::picking("temperature")?, offset).await?;
        expect_that!(page.total(), some(eq(2)));
        expect_that!(page.items(), len(eq(1)));
        let reduced = page.items().first().or_fail()?;
        expect_that!(members(reduced), elements_are![eq(&"temperature")]);
    }
    let beyond = page_at(Lists::picking("temperature")?, 2).await?;
    expect_that!(beyond.total(), some(eq(2)));
    expect_that!(beyond.items(), is_empty());
    let scoped = page_at(Lists::picking("scope")?, 0).await?;
    expect_that!(scoped.total(), some(eq(0)));
    expect_that!(scoped.items(), is_empty());
    Ok(())
}
