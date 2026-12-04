//! A post query under a body base answers the stored identifiers.

use andromeda_test_suite::{
    attribute_matcher::geo_property,
    base_identifiers::BaseIdentifiers,
    broker,
    entity_matcher::has_attribute,
    link_matcher::link_value,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{
        ContextDelivery,
        headers::{Link, RelationType},
    },
    model::NgsiLdMediaType,
};

/// Pins: Query Entities by POST selecting the Entity by type and id under a body @context `[{"@base": <base>}, core]`
/// answers 200 with the one Entity, whose `id`, `object`, `datasetId` and `objectList` entries are the stored URIs byte
/// for byte, as `application/json` with a Link header naming the JSON-LD context and no `@context` member, and as
/// `application/ld+json` with the request's @context, its `@base` entry included
/// Clause: 5.2.4, 5.2.6, 5.2.37, 5.5.7, 5.7.2.5, 6.3.6
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9008_a_post_query_under_a_body_base_answers_stored_identifiers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    let body_context = broker.with_context(ids.body_context()?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    let json = ids.query_entities(&body_context, NgsiLdMediaType::Json).await?;
    ids.expect_entities(&json, "application/json");
    let entity = json.outcome.items().first().or_fail()?;
    expect_that!(entity, has_attribute("location", geo_property()));
    expect_that!(entity.context.as_ref(), none());
    expect_that!(json.head.typed::<Link>().valid(), some(link_value(RelationType::JsonLdContext)));
    let json_ld = ids.query_entities(&body_context, NgsiLdMediaType::JsonLd).await?;
    ids.expect_entities(&json_ld, "application/ld+json");
    let entity_2 = json_ld.outcome.items().first().or_fail()?;
    expect_that!(entity_2, has_attribute("location", geo_property()));
    expect_that!(entity_2.context.as_ref(), some(eq(&ids.body_context()?)));
    Ok(())
}
