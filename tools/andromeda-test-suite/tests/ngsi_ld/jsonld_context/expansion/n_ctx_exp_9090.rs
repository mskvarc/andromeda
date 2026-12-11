//! A Property value written under a term for `hasValue` typed JSON is stored as the JSON literal.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, Reads, under_core},
    namespace::Namespace,
    written_value::written_value,
};
use googletest::prelude::*;
use sonic_rs::json;

/// The arrays written under the term.
const ARRAYS: [&str; 4] = ["[1]", "[[1, 2]]", "[1, 2]", r#"[{"code": "a"}]"#];

/// The literals that are not arrays, written under the term without a container.
const NON_ARRAYS: [&str; 3] = [r#"{"a": 1}"#, r#""text""#, "5"];

/// Pins: Create Entity with the value of a Property written under a term for `hasValue` typed `@json`, with an `@set`
/// container and without a container, as `[1]`, `[[1, 2]]`, `[1, 2]` and `[{"code": "a"}]` and, without a container, as
/// `{"a": 1}`, `"text"` and `5`, under a body @context and under a Link header naming a stored @context, answers 201,
/// and Retrieve Entity under the Core @context and under the stored @context that defines the term answers each literal
/// as written, as the `@value` of a `@json` value object
/// Clause: 4.6.4, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.6)
///
/// The type mapping `@json` makes the whole value one JSON literal before any container applies, so `"v": [1]` expands to
/// `hasValue` holding the literal `[1]`. Compaction under the Core @context, which aliases `type` to `@type`, writes a
/// JSON literal as the value object `{"@value": [1], "type": "@json"}`. The Core @context has absolute precedence in
/// compaction (clause 5.5.7), so the stored @context that defines the term answers the member under the Core key in the
/// same shape.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9090_a_property_value_written_under_a_term_typed_json_is_stored_as_the_json_literal() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let core = under_core(&broker);
    let mut probes = Probes::new(&namespace);
    for (members, literals) in [
        (r#""@type": "@json", "@container": "@set""#, ARRAYS.to_vec()),
        (r#""@type": "@json""#, ARRAYS.into_iter().chain(NON_ARRAYS).collect()),
    ] {
        let writers = Aliasing::of(Core::HasValue, members).writers(&broker).await?;
        for literal in literals {
            let written = written_value(literal.as_bytes())?;
            let expected = json!({"@value": written, "type": "@json"});
            writers
                .expect_value_stored(&core, Reads::CoreAndAliasing, &mut probes, literal, &expected)
                .await?;
        }
    }
    Ok(())
}
