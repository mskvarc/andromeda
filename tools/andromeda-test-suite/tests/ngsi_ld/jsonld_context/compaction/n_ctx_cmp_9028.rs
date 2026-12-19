//! A temporal answer under a prefix context holds the stored identifiers and instance ids.

use andromeda_test_suite::{
    base_identifiers::BaseIdentifiers,
    body_json::json_equals,
    broker,
    evolution_matcher::instance_id_at,
    identifier_prefix::{GENERATED_INSTANCES, prefix_document, under_prefix},
    namespace::Namespace,
    outcome::Done,
    remote_context::RemoteContexts,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{AttributeName, Context, NgsiLdMediaType},
    query::temporal_query::{self, TemporalProperty},
};

/// Pins: Query Temporal Evolution of Entities by POST under a body @context defining the prefix `ex` for the base of
/// every identifier and `inst` for `urn:ngsi-ld:attribute:instance:`, as `application/json` and as
/// `application/ld+json`, and Retrieve Temporal Evolution of Entity on `modifiedAt` under a Link header to a served
/// document defining both, answer 200 with `id`, the `owner` instance's `object` and `datasetId`, the `parent` instance's `object` and the
/// `route` instance's `objectList` entries as the stored URIs, and the `owner` instance's `instanceId` as the URI the
/// core @context answers, each byte for byte: an `instanceId` is a "Valid URI" (Table 5.2.6-2)
/// Clause: 4.5.8, 5.2.6, 5.7.3, 5.7.4
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9028_a_temporal_answer_under_a_prefix_context_holds_stored_identifiers_and_instance_ids() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let contexts = RemoteContexts::start().await?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    contexts
        .serve("ctx/prefix.jsonld", &prefix_document(ids.base()), Some("application/ld+json"))
        .await?;
    let under_core = ids.query_evolutions(&broker, NgsiLdMediaType::Json).await?;
    let core_evolution = under_core.outcome.items().first().or_fail()?;
    let instance_id = instance_id_at(core_evolution, &"owner".parse::<AttributeName>()?, 0)?.to_string();
    expect_that!(instance_id, starts_with(GENERATED_INSTANCES.as_str()));
    let prefixed = under_prefix(&broker, ids.base())?;
    for accept in [NgsiLdMediaType::Json, NgsiLdMediaType::JsonLd] {
        let label = format!("Query Temporal Evolution as {}", accept.media_type());
        let evolutions = ids.query_evolutions(&prefixed, accept).await?;
        ids.expect_evolutions(&evolutions, &label);
        expect_that!(&evolutions.body, json_equals("$[0].owner[0].instanceId", instance_id.as_str()), "{label}");
    }
    let linked = broker.with_context(Context::Single(contexts.reference("ctx/prefix.jsonld")?))?;
    let retrieved = linked
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&ids.e1)
        .selection(temporal_query::default_range().time_property(TemporalProperty::ModifiedAt))
        .send()
        .await?;
    ids.expect_evolution(retrieved.outcome.body(), "Retrieve Temporal Evolution");
    ids.expect_temporal(&retrieved.body, "$", "Retrieve Temporal Evolution");
    expect_that!(&retrieved.body, json_equals("$.owner[0].instanceId", instance_id.as_str()));
    Ok(())
}
