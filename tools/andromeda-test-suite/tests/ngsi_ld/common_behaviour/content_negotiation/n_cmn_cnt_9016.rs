//! A request without an accept is answered as json with a context link.

use andromeda_test_suite::{
    api_resource::API_ROOT,
    broker,
    broker_role::BrokerRole,
    link_header::link_target,
    namespace::Namespace,
    outcome::Done,
    raw_http::send_bytes,
    wire::{content_media_type, header_value},
};
use googletest::prelude::*;
use http::{
    Method,
    StatusCode,
    header::{CONTENT_LENGTH, CONTENT_TYPE},
    uri::PathAndQuery,
};
use ngsi_ld::{
    http::{
        headers::RelationType,
        operation::{NormalizedTemporal, QueryEntities, QueryMethod, QueryTemporalEvolution},
    },
    model::{APPLICATION_JSON, Entity, Lossless, Property},
    query::{builders::SelectorTypeBuilder, temporal_query::TemporalQuery},
};

/// Pins: Retrieve Entity, Query Entities by GET and by POST, and Query Temporal Evolution of Entities by POST, each
/// sent without an Accept header, answer 200 as application/json with a Link header naming the JSON-LD @context
/// Clause: 6.3.4, 6.3.6, 6.5.3.1, 6.4.3.2, 6.23.3.1, 6.24.3.1
#[gtest]
#[tokio::test]
async fn n_cmn_cnt_9016_a_request_without_an_accept_is_answered_as_json_with_a_context_link() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", Property::builder(80).observed_at("2020-09-01T12:00:00Z".parse()?))
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let selection = SelectorTypeBuilder::from(&vehicle_type).build()?;
    let after = TemporalQuery::after("2020-08-01T12:00:00Z".parse()?);
    let entities_query = broker.unchecked(
        &QueryEntities::builder()
            .entity_type(&selection)
            .method(QueryMethod::Post)
            .format(Lossless::Normalized)
            .build(),
    )?;
    let temporal_query = broker.unchecked(
        &QueryTemporalEvolution::builder()
            .entity_type(&selection)
            .temporal_q(&after)
            .method(QueryMethod::Post)
            .format(NormalizedTemporal)
            .build(),
    )?;
    let mut exchanges = vec![
        (Method::GET, format!("entities/{vehicle_id}"), Vec::new(), Vec::new()),
        (Method::GET, format!("entities?type={vehicle_type}"), Vec::new(), Vec::new()),
    ];
    for posted in [entities_query, temporal_query] {
        let request = posted.as_request();
        let target = request
            .uri()
            .path_and_query()
            .map(PathAndQuery::as_str)
            .and_then(|written| written.strip_prefix(API_ROOT))
            .or_fail()?;
        let media_type = header_value(request.headers(), &CONTENT_TYPE).or_fail()?;
        let fields = vec![
            (CONTENT_TYPE.as_str(), media_type.to_owned()),
            (CONTENT_LENGTH.as_str(), request.body().len().to_string()),
        ];
        exchanges.push((Method::POST, target.to_owned(), fields, request.body().to_vec()));
    }
    for (method, target, fields, body) in exchanges {
        let fields: Vec<(&str, &str)> = fields.iter().map(|(name, value)| (*name, value.as_str())).collect();
        // The HTTP client adds an Accept of its own to every request, so the requests are written to the socket.
        let response = send_bytes(BrokerRole::Front, &method, &target, &fields, &body).await?;
        expect_that!(response.status(), eq(StatusCode::OK), "{method} {target}");
        expect_that!(content_media_type(response.headers()), some(eq(&APPLICATION_JSON)), "{method} {target}");
        expect_that!(
            link_target(response.headers(), &RelationType::JsonLdContext)?,
            some(anything()),
            "{method} {target}"
        );
    }
    Ok(())
}
