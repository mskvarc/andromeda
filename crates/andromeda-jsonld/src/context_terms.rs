//! The terms of a processed context that a compact document written under it
//! is read through.
//!
//! Its aliases of core terms, its terms whose container reshapes what is
//! written under them and its terms that decide which keys of a written value
//! expansion keeps depend on the processed context alone, so a context
//! processed once for expansion or for compaction reads them once, when it is
//! processed, and every document of every operation under it borrows them.

use crate::{container_terms::container_terms, core_term_aliases::core_term_aliases, expansion_key_terms::expansion_key_terms};
use andromeda_ngsi_ld_representation::context_terms::ContextTerms;
use jsonld::{BlankIdBuf, Context, IriBuf};

/// The aliases of core terms, the container terms and the expansion key
/// terms `context` defines.
#[must_use]
pub fn context_terms(context: &Context<IriBuf, BlankIdBuf>) -> ContextTerms {
    let aliases = core_term_aliases(context);
    let containers = container_terms(context, &aliases);
    ContextTerms::new(aliases, containers, expansion_key_terms(context))
}

#[cfg(test)]
mod tests {
    use crate::{context_spec::ContextSpec, context_terms::context_terms, engine::processor::JsonLdEngine, test_documents::literal};
    use andromeda_ngsi_ld_representation::{container_terms::TermContainer, expansion_key_terms::TermReading};
    use jsonld::syntax::Keyword;
    use serde_json::json;
    use std::borrow::Cow;

    #[tokio::test]
    async fn the_terms_of_a_context_are_its_core_term_aliases_its_container_terms_and_its_key_terms() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("engine builds");
        let spec = ContextSpec::from_body(literal(&json!({
            "kind": "@type",
            "tags": {"@id": "http://example.org/tags", "@container": "@set"}
        })));
        let processed = engine.compactor(&spec).processed_context().await.expect("the context processes");

        let terms = context_terms(processed.active_context());

        pretty_assertions::assert_eq!(terms.aliases().core_name(Cow::Borrowed("kind")), "type");
        pretty_assertions::assert_eq!(terms.containers().container_of("tags"), Some(TermContainer::Set));
        pretty_assertions::assert_eq!(terms.containers().container_of("kind"), None);
        pretty_assertions::assert_eq!(terms.key_terms().reading_of("kind"), Some(TermReading::Keyword(Keyword::Type)));
        pretty_assertions::assert_eq!(terms.key_terms().reading_of("json"), Some(TermReading::Literal));
    }
}
