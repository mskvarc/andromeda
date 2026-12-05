//! The terms compaction may select for the IRI of a Core term.
//!
//! Clause 5.5.7 has an implementation "always consider the Core @context as
//! having absolute precedence" when it compacts. A request `@context` may
//! define a term of its own for a Core term's IRI (`"v": {"@id":
//! "ngsi-ld:hasValue", "@type": "@json"}`), and JSON-LD 1.1 term selection
//! (JSON-LD 1.1 API section 6.2.2) would pick it over the Core term wherever
//! its definition fits the value better, and write the member in the shape
//! that term gives. A context processed for compaction is therefore held
//! without those terms: a member or a type whose IRI is a Core term's is
//! compacted under the Core term, with the Core term's definition, on every
//! route that compacts under it.

use andromeda_ngsi_ld_vocabulary::expanded_to_compact;
use jsonld::{BlankIdBuf, Context, IriBuf, Term, context::BindingRef};

/// `context` without the terms it defines for the IRI of a Core term other
/// than the Core term itself.
#[must_use]
pub(crate) fn without_core_iri_terms(mut context: Context<IriBuf, BlankIdBuf>) -> Context<IriBuf, BlankIdBuf> {
    let terms: Vec<_> = context
        .definitions()
        .iter()
        .filter_map(|binding| match binding {
            BindingRef::Normal(term, definition) => match definition.value() {
                Some(Term::Id(id)) => expanded_to_compact(id.as_str()).filter(|core| *core != term.as_str()).map(|_| term.clone()),
                Some(Term::Keyword(_) | Term::Null) | None => None,
            },
            BindingRef::Type(_) => None,
        })
        .collect();
    for term in terms {
        context.set_normal(term, None);
    }
    context
}

#[cfg(test)]
mod tests {
    use crate::{
        context_spec::ContextSpec,
        engine::{core_iri_terms::without_core_iri_terms, processor::JsonLdEngine},
        test_documents::literal,
    };
    use serde_json::json;

    #[tokio::test]
    async fn a_term_for_a_core_iri_is_left_out_and_every_other_term_is_kept() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
        let spec = ContextSpec::from_body(literal(&json!({
            "v": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@type": "@json"},
            "Prop": "https://uri.etsi.org/ngsi-ld/Property",
            "kind": "@type",
            "speed": "https://example.org/speed"
        })));
        let processed = engine.compactor(&spec).processed_context().await.expect("the context processes");
        let context = without_core_iri_terms(processed.active_context().clone());
        for term in ["v", "Prop"] {
            assert!(!context.contains_term(term), "{term}");
        }
        for term in ["kind", "speed", "value", "Property"] {
            assert!(context.contains_term(term), "{term}");
        }
    }
}
