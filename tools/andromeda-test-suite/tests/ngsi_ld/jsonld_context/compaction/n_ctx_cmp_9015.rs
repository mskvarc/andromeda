//! A body base no identifier lies under changes nothing.

use andromeda_test_suite::{
    base_identifiers::{BaseIdentifiers, based_context},
    broker,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{http::ContextDelivery, model::NgsiLdMediaType};

/// Pins: Query Entities and Query Temporal Evolution of Entities by POST under a body @context whose `@base` is on
/// another host than every identifier answer 200 with `id`, `object`, `datasetId` and the `objectList` entries as the
/// stored URIs byte for byte
/// Clause: 5.5.7
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9015_a_body_base_no_identifier_lies_under_changes_nothing() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    let other_host = format!("https://other.test.andromeda/{namespace}/");
    let body_context = broker
        .with_context(based_context(Some(&other_host))?)?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let entities = ids.query_entities(&body_context, NgsiLdMediaType::Json).await?;
    ids.expect_entities(&entities, "Query Entities");
    let evolutions = ids.query_evolutions(&body_context, NgsiLdMediaType::Json).await?;
    ids.expect_evolutions(&evolutions, "Query Temporal Evolution");
    Ok(())
}
