//! A Relationship target written under a term for `hasObject` that is not typed as an identifier is refused.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, TERM, Written},
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: Create Entity with the target of a Relationship written as `"urn:x"` and as `["urn:x", "urn:y"]` under a term
/// defined as the plain IRI of `hasObject`, under a body @context and under a Link header naming a stored @context,
/// answers 400 `BadRequestData`
/// Clause: 5.2.6, 5.5.4, 5.5.7, JSON-LD 1.1 API section 5.3.2 (Value Expansion)
///
/// A term without a type mapping leaves `"urn:x"` the string literal `"urn:x"`, and a Relationship's `hasObject` holds a
/// node reference (Table 5.2.6-1: "Valid URI or an Array of Valid URIs"), so the expanded document has no target.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9098_a_relationship_target_written_under_a_term_not_typed_as_an_identifier_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut probes = Probes::new(&namespace);
    let writers = Aliasing::of(Core::HasObject, "").writers(&broker).await?;
    for target in [r#""urn:x""#, r#"["urn:x", "urn:y"]"#] {
        let node = format!(r#"{{"type": "Relationship", "{TERM}": {target}}}"#);
        writers.expect_refused(&mut probes, Written::Attribute(&node)).await?;
    }
    Ok(())
}
