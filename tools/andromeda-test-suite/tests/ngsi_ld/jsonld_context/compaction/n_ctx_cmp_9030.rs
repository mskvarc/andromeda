//! Concise and simplified answers under a body prefix hold the stored identifiers.

use andromeda_test_suite::{
    base_identifiers::BaseIdentifiers,
    body_json::json_equals,
    broker,
    identifier_prefix::under_prefix,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
    simplified_matcher::{has_length_at, has_value},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::{Lossless, NgsiLdMediaType},
};
use sonic_rs::json;

/// Pins: Query Entities by POST under a body @context defining the prefix `ex` for the base of every identifier answers
/// 200 in the concise representation with `id`, `owner` as `{"object": <e2>, "datasetId": <d1>}`, `parent.object` and
/// the `route` entries as the stored URIs, and in the simplified representation with `id`, `parent`, `owner` and the
/// `route` entries as the stored URIs, each byte for byte
/// Clause: 4.5.3.3, 4.5.4, 4.5.22.3, 5.2.6, 5.2.37
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9030_concise_and_simplified_answers_under_a_body_prefix_hold_stored_identifiers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    let prefixed = under_prefix(&broker, ids.base())?
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json));
    let concise = prefixed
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
    let simplified = prefixed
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
