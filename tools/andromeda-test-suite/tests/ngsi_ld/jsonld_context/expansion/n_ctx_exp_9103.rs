//! The content of a JSON property written under a term not typed JSON is refused.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, TERM, Written},
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: Create Entity with the `json` of a `JsonProperty` written as `{"code": "a"}`, `[1]` and `"s"` under a term
/// defined as the plain IRI of `hasJSON`, under a body @context and under a Link header naming a stored @context,
/// answers 400 `BadRequestData`
/// Clause: 4.5.24.2, 5.2.38, 5.5.4, 5.5.7, JSON-LD 1.1 API Expansion Algorithm step 13.6
///
/// Without the type mapping `@json` the content under the term is read as JSON-LD, where `json` holds "raw unexpandable
/// JSON which shall not be interpreted as JSON-LD using the supplied @context" (Table 5.2.38-1), so the expanded
/// document holds no JSON literal.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9103_the_content_of_a_json_property_written_under_a_term_not_typed_json_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut probes = Probes::new(&namespace);
    let writers = Aliasing::of(Core::HasJson, "").writers(&broker).await?;
    for content in [r#"{"code": "a"}"#, "[1]", r#""s""#] {
        let node = format!(r#"{{"type": "JsonProperty", "{TERM}": {content}}}"#);
        writers.expect_refused(&mut probes, Written::Attribute(&node)).await?;
    }
    Ok(())
}
