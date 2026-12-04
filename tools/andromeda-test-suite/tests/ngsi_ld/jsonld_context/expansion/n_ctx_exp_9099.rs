//! A dataset or instance identifier written under a term not typed as an identifier is refused.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, TERM, Written},
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: Create Entity with the `datasetId` and with the `instanceId` of a Property written as `"urn:x"` under a term
/// defined as the plain IRI of `datasetId` or `instanceId`, under a body @context and under a Link header naming a
/// stored @context, answers 400 `BadRequestData`
/// Clause: 5.2.5, 5.5.4, 5.5.7, JSON-LD 1.1 API section 5.3.2 (Value Expansion)
///
/// A term without a type mapping leaves `"urn:x"` a string literal, where `datasetId` and `instanceId` hold a node
/// reference (Table 5.2.5-1: "Valid URI"), so the expanded Property has no identifier.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9099_a_dataset_identifier_written_under_a_term_not_typed_as_an_identifier_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut probes = Probes::new(&namespace);
    let node = format!(r#"{{"type": "Property", "value": 1, "{TERM}": "urn:x"}}"#);
    for core in [Core::DatasetId, Core::InstanceId] {
        let writers = Aliasing::of(core, "").writers(&broker).await?;
        writers.expect_refused(&mut probes, Written::Attribute(&node)).await?;
    }
    Ok(())
}
