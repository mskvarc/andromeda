//! The average of the last n readings of a Sensor, read through Retrieve Temporal Evolution and Query Temporal Evolution
//! of Entities alike (clauses 5.7.3.4 and 5.7.4.4).

use crate::{
    aggregation_matcher::{has_aggregate, period},
    broker::BrokerClient,
    nth::nth,
    problem::problem,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::{
        EntityId,
        EntityTypeName,
        ErrorType,
        Input,
        NgsiLdMediaType,
        Property,
        Value,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::temporal_query::{self, builders::TemporalQueryBuilder},
};

/// The evolution of `id` with a `level` of each of `readings`, a value and the hour of 2026-11-06 it is observed at.
///
/// # Errors
///
/// Returns the error of the build when a member is not valid.
pub fn levels(id: &EntityId, entity_type: &EntityTypeName, readings: Vec<(Value, u32)>) -> Result<TemporalEntity<Input>> {
    let mut evolution = TemporalEntity::builder().id(id.clone()).entity_type(entity_type.clone());
    for (value, hour) in readings {
        evolution = evolution.property("level", Property::builder(value).observed_at(format!("2026-11-06T{hour:02}:00:00Z").parse()?));
    }
    Ok(evolution.build()?)
}

/// Requires Retrieve and Query, by GET and by POST, as `aggregatedValues` avg over the last `last_n` instances of the
/// `level` of `id`, named in attrs, to answer the one average `average`, or 400 `InvalidRequest` when there is none.
///
/// # Errors
///
/// Returns an error when a read expected to answer is refused.
pub async fn expect_last_average(broker: &BrokerClient, (id, entity_type): (&EntityId, &EntityTypeName), last_n: u64, average: Option<i64>) -> Result<()> {
    let selection = || -> Result<TemporalQueryBuilder> {
        Ok(temporal_query::after("2026-11-06T00:00:00Z".parse()?)
            .aggregation_methods([AggregationMethod::Avg])
            .last_n(last_n))
    };
    let Some(average) = average else {
        let reading = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
        let retrieved = reading
            .temporal()
            .retrieve_aggregated(id)
            .selection(selection()?)
            .attrs(vec!["level"])
            .send()
            .await;
        expect_that!(&retrieved, problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest), "lastN {last_n}");
        for method in [QueryMethod::Get, QueryMethod::Post] {
            let queried = reading
                .temporal()
                .query_aggregated(selection()?)
                .entity_type(entity_type)
                .attrs(vec!["level"])
                .method(method)
                .send()
                .await;
            expect_that!(
                &queried,
                problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest),
                "lastN {last_n} by {method:?}"
            );
        }
        return Ok(());
    };
    let reading = broker.with_accept(Accept::any());
    let answers = || has_aggregate("level", AggregationMethod::Avg, all!(len(eq(1)), nth(0, period().value(average))));
    let retrieved = reading
        .temporal()
        .retrieve_aggregated(id)
        .selection(selection()?)
        .attrs(vec!["level"])
        .send()
        .await?;
    expect_that!(retrieved.body(), answers(), "lastN {last_n}");
    for method in [QueryMethod::Get, QueryMethod::Post] {
        let queried = reading
            .temporal()
            .query_aggregated(selection()?)
            .entity_type(entity_type)
            .attrs(vec!["level"])
            .method(method)
            .send()
            .await?;
        expect_that!(queried.items(), elements_are![answers()], "lastN {last_n} by {method:?}");
    }
    Ok(())
}
