//! A languageMap is a JSON Object to every aggregation method.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    namespace::Namespace,
    problem::problem,
    raw_temporal,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::{ErrorType, NgsiLdMediaType, evolution::AggregationMethod},
    query::temporal_query,
};

/// Pins: over a Street whose name is a `LanguageProperty` of one language and then of two, Retrieve and Query as
/// `aggregatedValues`, by GET and by POST, refuse avg, max, min, stddev, sum and sumsq under attrs=name with 400
/// `InvalidRequest`, and without a list answer no period for avg, max and sum, the `distinctCount` 2 and the `totalCount` 2
/// Clause: Table 4.5.19.1-1, 4.5.18.2, 5.7.4.4
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9070_a_language_map_is_a_json_object_to_every_aggregation_method() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let street_id = namespace.urn("Street", 1)?;
    let street_type = namespace.entity_type("Street")?;
    let evolution = format!(
        r#"{{"id": "{street_id}", "type": "{street_type}", "name": [
            {{"type": "LanguageProperty", "languageMap": {{"nl": "Grote Markt"}}, "observedAt": "2026-11-06T08:00:00Z"}},
            {{"type": "LanguageProperty", "languageMap": {{"nl": "Grote Markt", "fr": "Grand-Place"}}, "observedAt": "2026-11-06T08:10:00Z"}}]}}"#
    );
    let created = raw_temporal::create(&broker, &evolution).await?;
    expect_that!(created.status(), eq(StatusCode::CREATED), "the body of the answer is {:?}", created.body());
    let refused = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    for method in [
        AggregationMethod::Avg,
        AggregationMethod::Max,
        AggregationMethod::Min,
        AggregationMethod::Stddev,
        AggregationMethod::Sum,
        AggregationMethod::Sumsq,
    ] {
        let selection = || -> Result<_> { Ok(temporal_query::after("2026-11-06T00:00:00Z".parse()?).aggregation_methods([method])) };
        let retrieved = refused
            .temporal()
            .retrieve_aggregated(&street_id)
            .selection(selection()?)
            .attrs(vec!["name"])
            .send()
            .await;
        expect_that!(&retrieved, problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest), "{method:?} retrieved");
        for binding in [QueryMethod::Get, QueryMethod::Post] {
            let queried = refused
                .temporal()
                .query_aggregated(selection()?)
                .entity_type(&street_type)
                .attrs(vec!["name"])
                .method(binding)
                .send()
                .await;
            expect_that!(
                &queried,
                problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest),
                "{method:?} queried by {binding:?}"
            );
        }
    }
    let window = [
        ("timerel", "after"),
        ("timeAt", "2026-11-06T00:00:00Z"),
        ("format", "aggregatedValues"),
        ("aggrMethods", "avg,max,sum,distinctCount,totalCount"),
    ];
    let retrieved = raw_temporal::retrieve(&broker, &street_id, &window).await?;
    let mut typed = vec![("type", street_type.as_str())];
    typed.extend(window);
    let queried = raw_temporal::query(&broker, &typed).await?;
    for (answer, name) in [(retrieved, "$.name"), (queried, "$[0].name")] {
        expect_that!(answer.status(), eq(StatusCode::OK), "{name}");
        for method in ["avg", "max", "sum"] {
            expect_that!(answer.body(), json_count(&format!("{name}.{method}"), 0), "{name}");
        }
        for method in ["distinctCount", "totalCount"] {
            expect_that!(answer.body(), json_equals(&format!("{name}.{method}[0][0]"), 2), "{name}");
        }
    }
    Ok(())
}
