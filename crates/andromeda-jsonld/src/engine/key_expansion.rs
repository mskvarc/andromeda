//! What a member key expands to under an active context.
//!
//! JSON-LD 1.1 expansion drops a key that expands to neither an IRI nor a
//! keyword (Expansion Algorithm step 13.3), so the member it names is lost
//! rather than refused. Such a key expands to null, when its term maps to null
//! or it has the form of a keyword (IRI Expansion step 2), or to something
//! that is no IRI: a blank node identifier, or text the IRI grammar does not
//! admit. A reader that has to tell such keys apart reads their expansion
//! here, through the IRI expansion the processor makes for a key.

use iri_rs::IriBuf;
use jsonld::{
    Context as ActiveContext,
    Id,
    Term,
    ValidId,
    context_processing::algorithm::{Action, expand_property_key},
};
use rdfx::{BlankIdBuf, vocabulary::no_vocabulary_mut};

/// What a member key expands to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeyExpansion {
    /// The key names the member of this IRI.
    Iri(IriBuf),
    /// The key is a JSON-LD keyword, or a term mapped to one.
    Keyword,
    /// The key expands to null: its term maps to null, or it has the form of
    /// a keyword without being one, so expansion drops the member it names.
    Null,
    /// The key expands to a blank node identifier or to text that is no IRI,
    /// so expansion drops the member it names.
    NoIri,
}

/// Expand `key` as a member key of `active`, vocabulary-relative and not
/// document-relative.
#[must_use]
pub fn expand_key(active: &ActiveContext<IriBuf, BlankIdBuf>, key: &str) -> KeyExpansion {
    // `Keep` never rejects and never drops, so neither outcome is reached.
    match expand_property_key(no_vocabulary_mut(), active, key, Action::Keep).ok().flatten().as_deref() {
        Some(Term::Id(Id::Valid(ValidId::Iri(iri)))) => KeyExpansion::Iri(iri.clone()), // clone: the processor's memoized term stays shared
        Some(Term::Keyword(_)) => KeyExpansion::Keyword,
        Some(Term::Null) => KeyExpansion::Null,
        Some(Term::Id(Id::Valid(ValidId::Blank(_)) | Id::Invalid(_))) | None => KeyExpansion::NoIri,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context_spec::ContextSpec,
        engine::{
            key_expansion::{KeyExpansion, expand_key},
            processor::JsonLdEngine,
        },
        test_documents::literal,
    };
    use sonic_rs::json;

    #[tokio::test]
    async fn a_key_expands_to_its_iri_a_keyword_null_or_no_iri() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("engine builds");
        let spec = ContextSpec::from_body(literal(&json!({ "ex": "https://example.org/" })));
        let context = engine.expansion_context(&spec).await.expect("the context processes");
        let iri = |text: &str| KeyExpansion::Iri(text.parse().expect("an IRI"));
        pretty_assertions::assert_eq!(expand_key(context.active(), "ex:a"), iri("https://example.org/a"));
        pretty_assertions::assert_eq!(expand_key(context.active(), "speed"), iri("https://uri.etsi.org/ngsi-ld/default-context/speed"));
        pretty_assertions::assert_eq!(expand_key(context.active(), "id"), KeyExpansion::Keyword);
        for key in ["ex:a{b", "ex:{", "ex:%", "ex:\"", "urn:x:{", "https://example.org/{"] {
            pretty_assertions::assert_eq!(expand_key(context.active(), key), KeyExpansion::NoIri, "{key}");
        }
    }

    /// JSON-LD 1.1 API, Create Term Definition step 14.1: a term defined as
    /// `null` or with a `null` `@id` maps to null, and IRI Expansion step 2
    /// expands a key of keyword form to null.
    #[tokio::test]
    async fn a_key_whose_term_maps_to_null_expands_to_null_and_a_blank_node_to_no_iri() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("engine builds");
        let spec = ContextSpec::from_body(literal(&json!({"dropped": null, "nulled": {"@id": null}, "ex": "https://example.org/"})));
        let context = engine.expansion_context(&spec).await.expect("the context processes");
        for key in ["dropped", "nulled", "@foo"] {
            pretty_assertions::assert_eq!(expand_key(context.active(), key), KeyExpansion::Null, "{key}");
        }
        pretty_assertions::assert_eq!(expand_key(context.active(), "_:b"), KeyExpansion::NoIri);
        for key in ["ex:a{b", "ex:{", "ex:%", "ex:\"", "urn:x:{", "https://example.org/{"] {
            pretty_assertions::assert_eq!(expand_key(context.active(), key), KeyExpansion::NoIri, "{key}");
        }
        pretty_assertions::assert_eq!(
            expand_key(context.active(), "ex:a"),
            KeyExpansion::Iri("https://example.org/a".parse().expect("an IRI"))
        );
    }

    /// JSON-LD 1.1 API, IRI Expansion step 6: a compact IRI whose prefix maps
    /// to null is no compact IRI, and stays the absolute IRI it spells.
    #[tokio::test]
    async fn a_compact_iri_whose_prefix_maps_to_null_is_the_iri_it_spells() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("engine builds");
        let spec = ContextSpec::from_body(literal(&json!({"ex": null})));
        let context = engine.expansion_context(&spec).await.expect("the context processes");
        pretty_assertions::assert_eq!(expand_key(context.active(), "ex:a"), KeyExpansion::Iri("ex:a".parse().expect("an IRI")));
    }
}
