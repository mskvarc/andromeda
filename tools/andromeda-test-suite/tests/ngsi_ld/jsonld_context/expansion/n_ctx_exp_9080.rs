//! A relative identifier under a referenced base is refused.

use andromeda_test_suite::{
    base_identifiers::{BaseIdentifiers, base_document},
    broker,
    namespace::Namespace,
    remote_context::RemoteContexts,
};
use googletest::prelude::*;
use ngsi_ld::model::Context;

/// Pins: Create Entity as `application/json` under a Link header naming a served @context that sets `@base`, whose
/// `id` is a relative reference, whose Relationship `object` is one, whose `datasetId` is one, or whose `objectList`
/// entry is one, written as an object or concise, answers 400 `BadRequestData` each time
/// Clause: 5.2.4, 5.2.6, 5.5.4
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9080_a_relative_identifier_under_a_referenced_base_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let contexts = RemoteContexts::start().await?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    contexts
        .serve("ctx/base.jsonld", &base_document(Some(ids.base())), Some("application/ld+json"))
        .await?;
    let linked = broker.with_context(Context::Single(contexts.reference("ctx/base.jsonld")?))?;
    for creation in ids.relative_creations()? {
        creation.expect_refused(&linked, "Link header").await?;
    }
    Ok(())
}
