//! A Property value written under a term for `hasValue` with an index or graph container is refused.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, Written, property},
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: Create Entity with the value of a Property written as `{"k1": 1, "k2": 2}` and as `{"code": "a"}` under a term
/// for `hasValue` with the container `@index`, and as `21` and as `{"code": "a"}` under one with the container `@graph`,
/// under a body @context and under a Link header naming a stored @context, answers 400 `BadRequestData`
/// Clause: 5.5.4, 5.5.7, JSON-LD 1.1 API Expansion Algorithm steps 13.8 and 13.12
///
/// Expansion keeps the keys of an `@index` map as `@index` members and wraps a `@graph` container's value in a graph
/// object. Neither is a value an NGSI-LD Property holds, so the expanded document is not an NGSI-LD document.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9097_a_property_value_written_under_a_term_with_an_index_or_graph_container_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut probes = Probes::new(&namespace);
    for (members, literals) in [
        (r#""@container": "@index""#, [r#"{"k1": 1, "k2": 2}"#, r#"{"code": "a"}"#]),
        (r#""@container": "@graph""#, ["21", r#"{"code": "a"}"#]),
    ] {
        let writers = Aliasing::of(Core::HasValue, members).writers(&broker).await?;
        for literal in literals {
            writers.expect_refused(&mut probes, Written::Attribute(&property(literal))).await?;
        }
    }
    Ok(())
}
