//! A Property value written under a term for `hasValue` that sets no language is stored without the context's default
//! language or direction.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, Reads, under_core},
    namespace::Namespace,
};
use googletest::prelude::*;
use serde_json::json;

/// Pins: Create Entity with the value of a Property written as `"bonjour"` under a term for `hasValue` that sets
/// `"@language": null` in an @context whose default `@language` is `"fr"`, and under a term that sets
/// `"@direction": null` in an @context whose default `@direction` is `"rtl"`, under a body @context and under a Link
/// header naming a stored @context, answers 201, and Retrieve Entity under the Core @context answers the plain string
/// `"bonjour"`
/// Clause: 4.6.4, 5.5.7, JSON-LD 1.1 API section 5.3.2 (Value Expansion)
///
/// A term definition whose `@language` or `@direction` is `null` overrides the default of the @context, so Value
/// Expansion leaves the string untagged, where the same string under `value` takes the default. The Core @context
/// defaults neither, so compaction writes the untagged string as itself.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9094_a_property_value_written_under_a_term_that_sets_no_language_is_stored_without_the_default() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let core = under_core(&broker);
    let mut probes = Probes::new(&namespace);
    for (members, defaults) in [
        (r#""@language": null"#, r#""@language": "fr""#),
        (r#""@direction": null"#, r#""@direction": "rtl""#),
    ] {
        let writers = Aliasing::of(Core::HasValue, members).under_defaults(defaults).writers(&broker).await?;
        writers
            .expect_value_stored(&core, Reads::Core, &mut probes, r#""bonjour""#, &json!("bonjour"))
            .await?;
    }
    Ok(())
}
