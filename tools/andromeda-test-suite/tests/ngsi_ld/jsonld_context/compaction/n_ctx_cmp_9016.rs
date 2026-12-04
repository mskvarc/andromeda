//! An answer under a body base is byte-identical to the answer under the core context.

use andromeda_test_suite::{base_identifiers::BaseIdentifiers, broker, core_context::core_context_list, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{http::ContextDelivery, model::NgsiLdMediaType};

/// Pins: Query Entities and Query Temporal Evolution of Entities by POST over an Entity whose identifiers are URNs the
/// base cannot shorten, under a body @context `[{"@base": "https://test.andromeda/<namespace>/things/"}, core]` and under
/// `[core]`, answer 200 with response bodies equal byte for byte
/// Clause: 5.5.7
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9016_an_answer_under_a_body_base_is_byte_identical_to_the_answer_under_the_core_context() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::urns(&namespace)?;
    let based = BaseIdentifiers::under_base(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    let under_base = broker.with_context(based.body_context()?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    let under_core = broker.with_context(core_context_list()?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    let entities = ids.query_entities(&under_base, NgsiLdMediaType::Json).await?;
    let core_entities = ids.query_entities(&under_core, NgsiLdMediaType::Json).await?;
    expect_that!(entities.body, eq(&core_entities.body));
    let evolutions = ids.query_evolutions(&under_base, NgsiLdMediaType::Json).await?;
    let core_evolutions = ids.query_evolutions(&under_core, NgsiLdMediaType::Json).await?;
    expect_that!(evolutions.body, eq(&core_evolutions.body));
    Ok(())
}
