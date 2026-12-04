//! A Property value written under a term for `hasValue` with a datatype is stored as a typed literal.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, Reads, under_core},
    namespace::Namespace,
};
use googletest::prelude::*;
use iri_rs::{Iri, iri};
use serde_json::json;

/// The datatype the term maps its values to.
const CELSIUS: Iri<&str> = iri!("https://example.org/Celsius");

/// Pins: Create Entity with the value of a Property written as `21` and as `"hot"` under a term for `hasValue` whose
/// type mapping is the datatype `https://example.org/Celsius`, under a body @context and under a Link header naming a
/// stored @context, answers 201, and Retrieve Entity under the Core @context and under the stored @context that defines
/// the term answers each as the typed literal
/// Clause: 4.6.4, 5.5.7, JSON-LD 1.1 API section 5.3.2 (Value Expansion)
///
/// Value Expansion makes a scalar under a term with a datatype type mapping the value object
/// `{"@value": 21, "@type": "https://example.org/Celsius"}`. Compaction under the Core @context, which aliases `type`
/// to `@type` and has no term for the datatype, keeps the value object and writes `@type` as `type`. The Core @context
/// has absolute precedence in compaction (clause 5.5.7), so the stored @context that defines the term answers the member
/// under the Core key in the same shape.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9091_a_property_value_written_under_a_term_with_a_datatype_is_stored_as_a_typed_literal() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let core = under_core(&broker);
    let mut probes = Probes::new(&namespace);
    let members = format!(r#""@type": "{CELSIUS}""#);
    let writers = Aliasing::of(Core::HasValue, &members).writers(&broker).await?;
    for (written, expected) in [
        ("21", json!({"@value": 21, "type": CELSIUS.as_str()})),
        (r#""hot""#, json!({"@value": "hot", "type": CELSIUS.as_str()})),
    ] {
        writers
            .expect_value_stored(&core, Reads::CoreAndAliasing, &mut probes, written, &expected)
            .await?;
    }
    Ok(())
}
