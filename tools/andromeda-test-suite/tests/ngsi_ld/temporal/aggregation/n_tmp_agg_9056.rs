//! An attribute the projection leaves out never refuses an aggregation.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    problem::problem,
    projected_rooms::{Lists, hourly, room},
};
use cefact_units::UnitCode;
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        ErrorType,
        NgsiLdMediaType,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
};

/// Pins: avg over a Room whose name is a String and whose load is recorded in two unit codes within one hour answers
/// 400 `BadRequestData` without a list, and 200 with the average temperature under pick=id,type,temperature and under
/// omit=load,name, on Retrieve Temporal Evolution and on Query Temporal Evolution of Entities
/// Clause: 5.7.3.5, 5.7.4.4, 5.7.4.5, 4.21, 4.5.19
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9056_an_attribute_the_projection_leaves_out_refuses_no_aggregation() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let evolution = room(&room_id, &room_type, 21, 40)?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;
    let load = TemporalEntity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property(
            "load",
            Property::builder(5).unit_code(UnitCode::Kgm).observed_at("2026-11-06T08:00:00Z".parse()?),
        )
        .property(
            "load",
            Property::builder(7).unit_code(UnitCode::Grm).observed_at("2026-11-06T08:30:00Z".parse()?),
        )
        .build()?;
    broker.temporal().create_or_update(&load).send().await?;
    let json = Accept::new(NgsiLdMediaType::Json);
    let mixed = broker
        .with_responses()
        .with_accept(json.clone())
        .temporal()
        .retrieve_aggregated(&room_id)
        .selection(hourly(AggregationMethod::Avg)?)
        .send()
        .await;
    expect_that!(&mixed, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    let reading = broker.with_accept(json);
    let averaged = || has_aggregate("temperature", AggregationMethod::Avg, all!(len(eq(1)), nth(0, period().value(21))));
    // Under `omit=load` the String name answers null for avg, which the typed reader cannot hold, so it is left out too.
    for lists in [Lists::picking("id,type,temperature")?, Lists::omitting("load,name")?] {
        let retrieved = reading
            .temporal()
            .retrieve_projected_aggregated(&room_id)
            .selection(hourly(AggregationMethod::Avg)?)
            .maybe_pick(lists.pick.clone())
            .maybe_omit(lists.omit.clone())
            .send()
            .await?;
        expect_that!(retrieved.body(), averaged(), "under {lists:?}");
        let page = reading
            .temporal()
            .query_projected_aggregated(hourly(AggregationMethod::Avg)?)
            .entity_type(&room_type)
            .maybe_pick(lists.pick.clone())
            .maybe_omit(lists.omit.clone())
            .send()
            .await?;
        expect_that!(page.items(), len(eq(1)), "under {lists:?}");
        expect_that!(page.items().first().or_fail()?, averaged(), "under {lists:?}");
    }
    Ok(())
}
