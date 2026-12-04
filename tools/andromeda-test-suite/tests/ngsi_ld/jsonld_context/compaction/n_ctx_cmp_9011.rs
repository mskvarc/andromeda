//! Concise and simplified answers under a body base hold the stored identifiers.

use andromeda_test_suite::{
    base_identifiers::BaseIdentifiers,
    body_json::json_equals,
    broker,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
    simplified_matcher::{has_length_at, has_value},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{ContextDelivery, headers::Accept, operation::QueryMethod},
    model::{Lossless, NgsiLdMediaType},
};
use serde_json::json;

/// Pins: Query Entities by POST under a body @context `[{"@base": <base>}, core]` answers 200 in the concise
/// representation with `owner` as `{"object": <e2>, "datasetId": <d1>}` and no `type`, `parent.object` and the
/// `route` entries as the stored URIs, and in the simplified representation with `parent` and `owner` as the stored
/// URI and the `route` entries as the stored URIs, each byte for byte. `owner` is written as its object although it
/// carries a `datasetId`: clause 4.5.4 writes the `dataset` map only "in the multi-attribute case (see clause
/// 4.5.5)", which clause 4.5.5.1 defines as "Attributes that simultaneously have more than one instance", and `owner`
/// has one
/// Clause: 4.5.3.3, 4.5.4, 4.5.5.1, 4.5.22.3, 5.5.7
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9011_concise_and_simplified_answers_under_a_body_base_hold_stored_identifiers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    let body_context = broker
        .with_context(ids.body_context()?)?
        .with_context_delivery(ContextDelivery::LdJsonBody)
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json));
    let concise = body_context
        .entities()
        .query()
        .form(Lossless::Concise)
        .method(QueryMethod::Post)
        .entity_type(&ids.entity_type)
        .ids(vec![ids.e1.clone()])
        .send()
        .await?;
    expect_that!(concise.outcome.items(), len(eq(1)));
    ids.expect_entity(concise.outcome.items().first().or_fail()?, "concise");
    let dataset = ids.d1.to_string();
    expect_that!(&concise.body, json_equals("$[0].id", ids.e1.as_str()));
    expect_that!(
        &concise.body,
        json_equals("$[0].owner", json!({"object": ids.e2.as_str(), "datasetId": dataset}))
    );
    expect_that!(&concise.body, json_equals("$[0].parent.object", ids.e2.as_str()));
    expect_that!(&concise.body, json_equals("$[0].route.objectList", json!([ids.s1.as_str(), ids.s2.as_str()])));
    let simplified = body_context
        .entities()
        .query_simplified()
        .method(QueryMethod::Post)
        .entity_type(&ids.entity_type)
        .ids(vec![ids.e1.clone()])
        .send()
        .await?;
    expect_that!(simplified.outcome.items(), len(eq(1)));
    let entity = simplified.outcome.items().first().or_fail()?;
    expect_that!(entity, has_id(&ids.e1));
    expect_that!(entity, has_value("parent", ids.e2.as_str()));
    expect_that!(entity, has_value("owner", ids.e2.as_str()));
    expect_that!(entity, has_length_at("route", [], 2));
    expect_that!(&simplified.body, json_equals("$[0].id", ids.e1.as_str()));
    expect_that!(&simplified.body, json_equals("$[0].parent", ids.e2.as_str()));
    expect_that!(&simplified.body, json_equals("$[0].owner", ids.e2.as_str()));
    expect_that!(&simplified.body, json_equals("$[0].route", json!([ids.s1.as_str(), ids.s2.as_str()])));
    Ok(())
}
