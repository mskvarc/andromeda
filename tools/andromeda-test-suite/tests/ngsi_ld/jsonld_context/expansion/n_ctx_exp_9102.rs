//! A language map written under a term without a language container is refused.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, TERM, Written},
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: Create Entity with the `languageMap` of a `LanguageProperty` written as `{"fr": "bonjour", "en": "hello"}` under
/// a term defined as the plain IRI of `hasLanguageMap`, under a body @context and under a Link header naming a stored
/// @context, answers 400 `BadRequestData`
/// Clause: 4.6.5, 5.2.32, 5.5.4, 5.5.7, JSON-LD 1.1 API Expansion Algorithm step 13.7
///
/// Without the container `@language` the object under the term expands to a node whose members `fr` and `en` are
/// properties, where `languageMap` holds language-tagged strings (Table 5.2.32-1: "String Property Values defined in
/// multiple natural languages"), so the expanded document is not an NGSI-LD document.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9102_a_language_map_written_under_a_term_without_a_language_container_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut probes = Probes::new(&namespace);
    let writers = Aliasing::of(Core::HasLanguageMap, "").writers(&broker).await?;
    let node = format!(r#"{{"type": "LanguageProperty", "{TERM}": {{"fr": "bonjour", "en": "hello"}}}}"#);
    writers.expect_refused(&mut probes, Written::Attribute(&node)).await?;
    Ok(())
}
