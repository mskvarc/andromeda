//! A Property value written under a term for `hasValue` with a language or a direction is stored tagged.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, Reads, under_core},
    namespace::Namespace,
};
use googletest::prelude::*;
use serde_json::json;

/// Pins: Create Entity with the value of a Property written as `"bonjour"` under a term for `hasValue` whose definition
/// holds `"@language": "fr"`, `"@direction": "rtl"`, or both, under a body @context and under a Link header naming a
/// stored @context, answers 201, and Retrieve Entity under the Core @context and under the stored @context that defines
/// the term answers the value object that keeps the language and the direction
/// Clause: 4.6.4, 5.5.7, JSON-LD 1.1 API section 5.3.2 (Value Expansion)
///
/// Value Expansion adds the term's language and direction to a string, giving the value object
/// `{"@value": "bonjour", "@language": "fr"}`, `{"@value": "bonjour", "@direction": "rtl"}` or both members. The Core
/// @context sets neither a default language nor a default direction, so compaction keeps every tag. The Core @context
/// has absolute precedence in compaction (clause 5.5.7), so the stored @context that defines the term answers the member
/// under the Core key in the same shape.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9092_a_property_value_written_under_a_term_with_a_language_or_a_direction_is_stored_tagged() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let core = under_core(&broker);
    let mut probes = Probes::new(&namespace);
    for (members, expected) in [
        (r#""@language": "fr""#, json!({"@value": "bonjour", "@language": "fr"})),
        (r#""@direction": "rtl""#, json!({"@value": "bonjour", "@direction": "rtl"})),
        (
            r#""@language": "fr", "@direction": "rtl""#,
            json!({"@value": "bonjour", "@language": "fr", "@direction": "rtl"}),
        ),
    ] {
        let writers = Aliasing::of(Core::HasValue, members).writers(&broker).await?;
        writers
            .expect_value_stored(&core, Reads::CoreAndAliasing, &mut probes, r#""bonjour""#, &expected)
            .await?;
    }
    Ok(())
}
