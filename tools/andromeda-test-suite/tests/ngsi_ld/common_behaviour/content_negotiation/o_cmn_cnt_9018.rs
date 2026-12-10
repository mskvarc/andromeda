//! The post query bindings refuse an accept they cannot serve with their own list.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    namespace::Namespace,
    not_acceptable::not_acceptable,
    wire::accept,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::operation::{NormalizedTemporal, QueryEntities, QueryMethod, QueryTemporalEvolution},
    model::Lossless,
    query::{builders::SelectorTypeBuilder, temporal_query::TemporalQuery},
};

/// Pins: Query Entities and Query Temporal Evolution of Entities by POST, each with a valid query and accepting only
/// text/csv, answer 406 with a body holding only `availableRepresentations`: application/json, application/ld+json
/// and application/geo+json for Query Entities, application/json and application/ld+json for the temporal query
/// Clause: 6.3.4, 6.23.3.1, 6.24.3.1
/// Recorded: clause 6.3.4 requires the 406 body to contain the list of the available representations without fixing
/// its shape; Andromeda answers an object holding only `availableRepresentations`, the media types the endpoint
/// renders, in the order of clause 6.3.4
#[gtest]
#[tokio::test]
async fn o_cmn_cnt_9018_the_post_query_bindings_refuse_an_accept_they_cannot_serve_with_their_own_list() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let selection = SelectorTypeBuilder::from(&namespace.entity_type("Vehicle")?).build()?;
    let after = TemporalQuery::after("2020-08-01T12:00:00Z".parse()?);
    let entities_query = broker.unchecked(
        &QueryEntities::builder()
            .entity_type(&selection)
            .method(QueryMethod::Post)
            .format(Lossless::Normalized)
            .build(),
    )?;
    let answer = broker.send_unchecked(accept(entities_query, "text/csv")).await;
    let (_, body) = not_acceptable(&answer).or_fail()?;
    expect_that!(body, json_count("$", 1));
    expect_that!(body, json_count("$.availableRepresentations", 3));
    expect_that!(body, json_equals("$.availableRepresentations[0]", "application/json"));
    expect_that!(body, json_equals("$.availableRepresentations[1]", "application/ld+json"));
    expect_that!(body, json_equals("$.availableRepresentations[2]", "application/geo+json"));
    let temporal_query = broker.unchecked(
        &QueryTemporalEvolution::builder()
            .entity_type(&selection)
            .temporal_q(&after)
            .method(QueryMethod::Post)
            .format(NormalizedTemporal)
            .build(),
    )?;
    let answer_2 = broker.send_unchecked(accept(temporal_query, "text/csv")).await;
    let (_, body_2) = not_acceptable(&answer_2).or_fail()?;
    expect_that!(body_2, json_count("$", 1));
    expect_that!(body_2, json_count("$.availableRepresentations", 2));
    expect_that!(body_2, json_equals("$.availableRepresentations[0]", "application/json"));
    expect_that!(body_2, json_equals("$.availableRepresentations[1]", "application/ld+json"));
    Ok(())
}
