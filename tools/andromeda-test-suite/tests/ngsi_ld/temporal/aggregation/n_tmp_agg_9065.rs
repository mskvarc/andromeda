//! A String beside a number answers no period for an average.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    problem::problem,
    projected_rooms::{Lists, hourly},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::{
        ErrorType,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
};

/// Pins: over two Rooms, one with a temperature of 21 and the String name Lab and one with that name alone, Retrieve of
/// each and Query of both by GET and by POST, as `aggregatedValues` avg and `totalCount` per hour without a list, answer
/// the temperature average 21 and, for each name, an empty avg and a count of 1; as avg alone the Room with nothing but
/// the name still answers with it; and under omit=temperature so do both Rooms, while pick=id,type,name answers 400
/// `InvalidRequest`
/// Clause: 4.5.0, 4.5.19, 4.5.19.1, 5.7.3.4, 5.7.4.4
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9065_a_string_beside_a_number_answers_no_period_for_an_average() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_type = namespace.entity_type("Room")?;
    let measured_id = namespace.urn("Room", 1)?;
    let named_id = namespace.urn("Room", 2)?;
    let observed = "2026-11-06T08:00:00Z";
    let named = |id| -> Result<_> {
        Ok(TemporalEntity::builder()
            .id(id)
            .entity_type(room_type.clone())
            .property("name", Property::builder("Lab").observed_at(observed.parse()?)))
    };
    let measured = named(measured_id.clone())?.property("temperature", Property::builder(21).observed_at(observed.parse()?));
    for evolution in [measured.build()?, named(named_id.clone())?.build()?] {
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    let methods = [AggregationMethod::Avg, AggregationMethod::TotalCount];
    let counted = || has_aggregate("name", AggregationMethod::TotalCount, all!(len(eq(1)), nth(0, period().value(1))));
    let valueless = || has_aggregate("name", AggregationMethod::Avg, len(eq(0)));
    let averaged = || has_aggregate("temperature", AggregationMethod::Avg, all!(len(eq(1)), nth(0, period().value(21))));
    let reading = broker.with_accept(Accept::any());
    let retrieved = reading
        .temporal()
        .retrieve_aggregated(&measured_id)
        .selection(hourly(AggregationMethod::Avg)?.aggregation_methods(methods))
        .send()
        .await?;
    expect_that!(retrieved.body(), all!(averaged(), valueless(), counted()));
    let retrieved = reading
        .temporal()
        .retrieve_aggregated(&named_id)
        .selection(hourly(AggregationMethod::Avg)?)
        .send()
        .await?;
    expect_that!(retrieved.body(), valueless());
    for binding in [QueryMethod::Get, QueryMethod::Post] {
        let queried = reading
            .temporal()
            .query_aggregated(hourly(AggregationMethod::Avg)?.aggregation_methods(methods))
            .entity_type(&room_type)
            .method(binding)
            .send()
            .await?;
        expect_that!(queried.items(), len(eq(2)), "by {binding:?}");
        let measured = queried.items().iter().find(|room| room.id == measured_id).or_fail()?;
        expect_that!(measured, all!(averaged(), valueless(), counted()), "by {binding:?}");
        let named = queried.items().iter().find(|room| room.id == named_id).or_fail()?;
        expect_that!(named, all!(valueless(), counted()), "by {binding:?}");
        for omit in [None, Lists::omitting("temperature")?.omit] {
            let queried = reading
                .temporal()
                .query_projected_aggregated(hourly(AggregationMethod::Avg)?)
                .entity_type(&room_type)
                .maybe_omit(omit.clone())
                .method(binding)
                .send()
                .await?;
            expect_that!(queried.items(), len(eq(2)), "by {binding:?}, omitting {omit:?}");
            for room in queried.items() {
                expect_that!(room, valueless(), "by {binding:?}, omitting {omit:?}");
            }
        }
        let refused = broker
            .with_responses()
            .with_accept(Accept::any())
            .temporal()
            .query_projected_aggregated(hourly(AggregationMethod::Avg)?)
            .entity_type(&room_type)
            .maybe_pick(Lists::picking("id,type,name")?.pick)
            .method(binding)
            .send()
            .await;
        expect_that!(&refused, problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest), "by {binding:?}");
    }
    Ok(())
}
