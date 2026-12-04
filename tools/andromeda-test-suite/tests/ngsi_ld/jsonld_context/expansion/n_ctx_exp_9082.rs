//! Absolute identifiers under a body base are stored as written.

use andromeda_test_suite::{base_identifiers::BaseIdentifiers, broker, namespace::Namespace};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, CreateOutcome, headers::Accept},
    model::NgsiLdMediaType,
};
use percent_encoding::percent_decode_str;

/// Pins: Create Entity under a body @context `[{"@base": <base>}, core]` whose `id`, `object`, `datasetId` and
/// `objectList` entries are absolute URIs answers 201 with a `Location` naming the Entity, and Retrieve Entity under
/// the core @context answers the same URIs byte for byte
/// Clause: 5.5.7, 5.6.1
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9082_absolute_identifiers_under_a_body_base_are_stored_as_written() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let body_context = broker.with_context(ids.body_context()?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    let created = body_context.with_responses().entities().create(&ids.entity(&ids.e1, None)?).send().await?;
    expect_that!(created.status, eq(StatusCode::CREATED));
    let location = match &created.outcome {
        CreateOutcome::Created { location } | CreateOutcome::PartiallyCreated { location, .. } => location
            .valid()
            .map(|location| percent_decode_str(location.as_str()).decode_utf8_lossy().into_owned()),
    };
    expect_that!(location, some(ends_with(ids.e1.as_str())));
    let retrieved = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&ids.e1)
        .send()
        .await?;
    ids.expect_entity(retrieved.outcome.body(), "Retrieve Entity");
    ids.expect_normalized(&retrieved.body, "$", "Retrieve Entity");
    Ok(())
}
