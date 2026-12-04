//! A relative entity id under a body base is refused.

use andromeda_test_suite::{base_identifiers::BaseIdentifiers, broker, namespace::Namespace};
use googletest::prelude::*;
use ngsi_ld::http::ContextDelivery;

/// Pins: Create Entity under a body @context `[{"@base": <base>}, core]` whose `id` is the relative reference `e1`
/// answers 400 `BadRequestData`, and Retrieve Entity of the absolute identifier it would resolve to, under the core
/// @context, answers 404 `ResourceNotFound`
/// Clause: 5.2.4, 5.5.4, 5.6.1.4
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9078_a_relative_entity_id_under_a_body_base_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let creations = ids.relative_creations()?;
    let relative_id = creations.first().or_fail()?;
    let body_context = broker.with_context(ids.body_context()?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    relative_id.expect_refused(&body_context, "body @base").await?;
    ids.expect_absent(&broker, "after the refusal").await;
    Ok(())
}
