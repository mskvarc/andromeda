//! A Property value written under a term for `hasValue` with a list container is stored as a list.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, Reads, under_core},
    namespace::Namespace,
};
use googletest::prelude::*;
use serde_json::json;

/// Pins: Create Entity with the value of a Property written as `[1, 2]` and as `["a", "b"]` under a term for `hasValue`
/// with the container `@list`, under a body @context and under a Link header naming a stored @context, answers 201, and
/// Retrieve Entity under the Core @context and under the stored @context that defines the term answers each as a list
/// object
/// Clause: 4.6.4, 5.5.7, JSON-LD 1.1 API section 5.3.2 (Value Expansion), Expansion Algorithm step 13.11
///
/// A term with the container `@list` makes an array the list `{"@list": [1, 2]}`, which is ordered and distinct from the
/// set `[1, 2]`. Compaction under the Core @context, where `value` has no container, writes a list object as
/// `{"@list": [1, 2]}`. The Core @context has absolute precedence in compaction (clause 5.5.7), so the stored @context
/// that defines the term answers the member under the Core key in the same shape.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9095_a_property_value_written_under_a_term_with_a_list_container_is_stored_as_a_list() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let core = under_core(&broker);
    let mut probes = Probes::new(&namespace);
    let writers = Aliasing::of(Core::HasValue, r#""@container": "@list""#).writers(&broker).await?;
    for (written, expected) in [("[1, 2]", json!({"@list": [1, 2]})), (r#"["a", "b"]"#, json!({"@list": ["a", "b"]}))] {
        writers
            .expect_value_stored(&core, Reads::CoreAndAliasing, &mut probes, written, &expected)
            .await?;
    }
    Ok(())
}
