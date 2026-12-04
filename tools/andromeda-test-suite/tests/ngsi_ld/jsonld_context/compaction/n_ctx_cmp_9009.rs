//! A temporal post query under a body base answers the stored identifiers.

use andromeda_test_suite::{base_identifiers::BaseIdentifiers, broker, link_matcher::link_value, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::{
        ContextDelivery,
        headers::{Link, RelationType},
    },
    model::NgsiLdMediaType,
};

/// Pins: Query Temporal Evolution of Entities by POST on `modifiedAt` selecting the Entity by type and id under a body
/// @context `[{"@base": <base>}, core]` answers 200 with the one Entity, whose `id`, one `owner` instance with `object`
/// and `datasetId`, and one `route` instance with its `objectList` entries are the stored URIs byte for byte, as
/// `application/json` and as `application/ld+json` with the request's @context, its `@base` entry included
/// Clause: 5.2.6, 5.5.7, 5.7.4, 6.3.6
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9009_a_temporal_post_query_under_a_body_base_answers_stored_identifiers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    let body_context = broker.with_context(ids.body_context()?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    let json = ids.query_evolutions(&body_context, NgsiLdMediaType::Json).await?;
    ids.expect_evolutions(&json, "application/json");
    expect_that!(json.head.typed::<Link>().valid(), some(link_value(RelationType::JsonLdContext)));
    let json_ld = ids.query_evolutions(&body_context, NgsiLdMediaType::JsonLd).await?;
    ids.expect_evolutions(&json_ld, "application/ld+json");
    let evolution = json_ld.outcome.items().first().or_fail()?;
    expect_that!(evolution.context.as_ref(), some(eq(&ids.body_context()?)));
    Ok(())
}
