//! A base of another scheme makes no identifier relative.

use andromeda_test_suite::{
    base_identifiers::{BaseIdentifiers, based_context},
    broker,
    evolution_matcher::instance_id_at,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::ContextDelivery,
    model::{AttributeName, NgsiLdMediaType, Uri},
};

/// Pins: Query Entities and Query Temporal Evolution of Entities by POST under a body @context `[{"@base":
/// "urn:ngsi-ld:"}, core]`, over an Entity whose `id`, `object` and `datasetId` are URNs the base could shorten,
/// answer 200 with each of them as the URN stored, byte for byte, and the `instanceId` of the `owner` instance a URI
/// with a scheme
/// Clause: 5.2.4, 5.2.6, 5.5.7, 5.7.2.5, 5.7.4
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9010_a_base_of_another_scheme_makes_no_identifier_relative() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::urns(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    let urn_base = broker
        .with_context(based_context(Some(ids.base()))?)?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let entities = ids.query_entities(&urn_base, NgsiLdMediaType::Json).await?;
    ids.expect_entities(&entities, "Query Entities");
    let evolutions = ids.query_evolutions(&urn_base, NgsiLdMediaType::Json).await?;
    ids.expect_evolutions(&evolutions, "Query Temporal Evolution");
    let evolution = evolutions.outcome.items().first().or_fail()?;
    let instance_id = instance_id_at(evolution, &"owner".parse::<AttributeName>()?, 0)?;
    expect_that!(instance_id.to_string().parse::<Uri>(), ok(anything()));
    Ok(())
}
