//! A post query under a body prefix answers the stored identifiers, and the answered id addresses the entity.

use andromeda_test_suite::{
    base_identifiers::BaseIdentifiers,
    broker,
    identifier_prefix::{prefixed_context, under_prefix},
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{http::headers::Accept, model::NgsiLdMediaType};

/// Pins: Query Entities by POST under a body @context `[{"ex": <base>, "inst": "urn:ngsi-ld:attribute:instance:"},
/// core]`, whose prefix `ex` begins every identifier of the Entity, answers 200 with `id`, `object`, `datasetId` and the
/// `objectList` entries as the stored URIs byte for byte, as `application/json` and as `application/ld+json` with the
/// request's @context, and Retrieve Entity with the `id` the query answered in the path answers 200 with the Entity:
/// the path variable is "Id (URI) of the entity to be retrieved" (Table 6.5.2-1) and is read under no @context
/// Clause: 4.5.1, 5.2.4, 5.2.6, 5.2.37, 5.7.2.5, 6.5.2
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9027_a_post_query_under_a_body_prefix_answers_stored_identifiers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    let prefixed = under_prefix(&broker, ids.base())?;
    let json = ids.query_entities(&prefixed, NgsiLdMediaType::Json).await?;
    ids.expect_entities(&json, "application/json");
    let json_ld = ids.query_entities(&prefixed, NgsiLdMediaType::JsonLd).await?;
    ids.expect_entities(&json_ld, "application/ld+json");
    let entity = json_ld.outcome.items().first().or_fail()?;
    expect_that!(entity.context.as_ref(), some(eq(&prefixed_context(ids.base())?)));
    let answered = json.outcome.items().first().or_fail()?.id.clone();
    let retrieved = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&answered)
        .send()
        .await?;
    ids.expect_entity(retrieved.outcome.body(), "Retrieve Entity by the answered id");
    ids.expect_normalized(&retrieved.body, "$", "Retrieve Entity by the answered id");
    Ok(())
}
