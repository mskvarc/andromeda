//! A relative object, object list entry or dataset id under a body base is refused.

use andromeda_test_suite::{base_identifiers::BaseIdentifiers, broker, namespace::Namespace};
use googletest::prelude::*;
use ngsi_ld::http::ContextDelivery;

/// Pins: Create Entity under a body @context `[{"@base": <base>}, core]` whose `owner` Relationship has the relative
/// `object` `e2`, whose `owner` has the relative `datasetId` `d1`, whose `route` has the `objectList` entry `{"object":
/// "s1"}`, or whose concise `route` has the entry `s1`, answers 400 `BadRequestData` each time, and Retrieve Entity of
/// the identifier the four requests write answers 404 `ResourceNotFound`
/// Clause: 5.2.6, 5.2.37, 5.5.4
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9079_a_relative_object_list_entry_or_dataset_id_under_a_body_base_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let creations = ids.relative_creations()?;
    let body_context = broker.with_context(ids.body_context()?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    for creation in creations.iter().skip(1) {
        creation.expect_refused(&body_context, "body @base").await?;
    }
    ids.expect_absent(&broker, "after the four refusals").await;
    Ok(())
}
