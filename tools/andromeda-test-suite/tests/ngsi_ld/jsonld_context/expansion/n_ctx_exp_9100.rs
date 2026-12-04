//! A vocabulary term written under a term not typed as a vocabulary term is refused.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, TERM, Written},
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: Create Entity with the `vocab` of a `VocabProperty` written as `"Celsius"` and as `["Celsius", "Kelvin"]`, the
/// `valueType` of a Property written as `"Celsius"`, and the `objectType` of a Relationship written as `"Building"`,
/// each under a term defined as the plain IRI of its core term, under a body @context and under a Link header naming a
/// stored @context, answers 400 `BadRequestData`
/// Clause: 5.2.5, 5.2.6, 5.2.35, 5.5.4, 5.5.7, JSON-LD 1.1 API section 5.3.2 (Value Expansion)
///
/// A term without the type mapping `@vocab` leaves each string a literal, where these members hold strings "type coerced
/// to URIs based on the supplied @context" (Table 5.2.35-1 for `vocab`), so the expanded document has no term IRI.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9100_a_vocabulary_term_written_under_a_term_not_typed_as_a_vocabulary_term_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut probes = Probes::new(&namespace);
    for (core, nodes) in [
        (
            Core::HasVocab,
            vec![
                format!(r#"{{"type": "VocabProperty", "{TERM}": "Celsius"}}"#),
                format!(r#"{{"type": "VocabProperty", "{TERM}": ["Celsius", "Kelvin"]}}"#),
            ],
        ),
        (Core::HasValueType, vec![format!(r#"{{"type": "Property", "value": 1, "{TERM}": "Celsius"}}"#)]),
        (
            Core::HasObjectType,
            vec![format!(r#"{{"type": "Relationship", "object": "urn:x", "{TERM}": "Building"}}"#)],
        ),
    ] {
        let writers = Aliasing::of(core, "").writers(&broker).await?;
        for node in &nodes {
            writers.expect_refused(&mut probes, Written::Attribute(node)).await?;
        }
    }
    Ok(())
}
