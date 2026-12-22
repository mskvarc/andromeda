//! A projection leaving an aggregated evolution no member is not found.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    outcome::Upserted,
    problem::problem,
    projected_rooms::{Lists, hourly, members, room},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        ErrorType,
        NgsiLdMediaType,
        Property,
        Scope,
        evolution::{AggregationMethod, ScopeInstance, TemporalEntity},
    },
};

/// Pins: Retrieve Temporal Evolution as `aggregatedValues` `totalCount` of a scoped Room answers 404
/// `ResourceNotFound` under a pick of an attribute only another Room holds, a pick of one nothing holds, an omit naming
/// every member, and pick=scope; a pick of `id`, `type` and the attribute only the other Room holds answers 200 with
/// `id` and `type` alone
/// Clause: 5.7.3.4, 5.7.3.5, 4.21, 4.5.19.0
/// Recorded: 5.7.1.4 raises `ResourceNotFound` when the Entity holds none of the Attributes in attrs, which Table
/// 6.5.3.1-1 makes a synonym for pick; whether a pick or an omit that leaves the Entity no member is the same failure is
/// left open. Andromeda answers 404 `ResourceNotFound` in every temporal representation
#[gtest]
#[tokio::test]
async fn o_tmp_agg_9052_a_projection_leaving_an_aggregated_evolution_no_member_is_not_found() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let elsewhere = namespace.attribute("pressure")?;
    let nowhere = namespace.attribute("unknown")?;
    let evolution = room(&room_id, &room_type, 21, 40)?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;
    let scoped = TemporalEntity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .scope(ScopeInstance::new("/Madrid".parse::<Scope>()?).with_observed_at("2026-11-06T08:00:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&scoped).send().await?;
    let other = TemporalEntity::builder()
        .id(namespace.urn("Room", 2)?)
        .entity_type(room_type)
        .property(elsewhere.clone(), Property::builder(1013).observed_at("2026-11-06T08:00:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&other).send().await?.created()?;
    let json = Accept::new(NgsiLdMediaType::Json);
    let refusing = broker.with_responses().with_accept(json.clone());
    for lists in [
        Lists::picking(elsewhere.as_ref())?,
        Lists::picking(nowhere.as_ref())?,
        Lists::omitting("id,type,scope,temperature,humidity,name")?,
        Lists::picking("scope")?,
    ] {
        let answer = refusing
            .temporal()
            .retrieve_projected_aggregated(&room_id)
            .selection(hourly(AggregationMethod::TotalCount)?)
            .maybe_pick(lists.pick.clone())
            .maybe_omit(lists.omit.clone())
            .send()
            .await;
        expect_that!(
            &answer,
            problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound).with_title(),
            "under {lists:?}"
        );
    }
    let kept = Lists::picking(&format!("id,type,{elsewhere}"))?;
    let retrieved = broker
        .with_accept(json)
        .temporal()
        .retrieve_projected_aggregated(&room_id)
        .selection(hourly(AggregationMethod::TotalCount)?)
        .maybe_pick(kept.pick)
        .send()
        .await?;
    expect_that!(members(retrieved.body()), elements_are![eq(&"id"), eq(&"type")]);
    Ok(())
}
