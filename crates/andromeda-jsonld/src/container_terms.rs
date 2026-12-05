//! The terms of a processed context whose container reshapes what is
//! compacted under them.
//!
//! Which terms do is a property of the processed context alone, read here once
//! for every reader of a document compacted under it. The containers the Core
//! `@context` gives a core term under its own name are the NGSI-LD shape of
//! that term and are left out.
//!
//! A term whose type mapping is `@json` is left out whatever its container:
//! the JSON-LD 1.1 API Expansion Algorithm, step 13.6, takes the whole value
//! of a key whose term has that type mapping as one JSON literal before any
//! container mapping is read, so an array under such a term is the literal
//! itself and never a container's array of one. That holds for a term for
//! `ngsi-ld:hasJSON` typed `@json` with `@set`, which reads as the core term
//! does, and for every term of the user's own vocabulary.
//!
//! A term that redefines the core term it stands for (`core_term_aliases`) is
//! left out too: a member under it is held as written for the JSON-LD
//! processor, which reads its container itself.

use andromeda_ngsi_ld_representation::{
    container_terms::{ContainerTerms, TermContainer},
    core_term_aliases::CoreTermAliases,
};
use andromeda_ngsi_ld_vocabulary::expanded_to_compact;
use jsonld::{
    BlankIdBuf,
    ContainerKind,
    Context,
    IriBuf,
    Term,
    Type,
    context::{BindingRef, NormalTermDefinition},
    syntax::Keyword,
};

/// The container kinds that write the values of a term as the values of an
/// object keyed by what the container names.
const MAP_CONTAINERS: [ContainerKind; 4] = [ContainerKind::Index, ContainerKind::Id, ContainerKind::Type, ContainerKind::Graph];

/// Every term of `context` whose container reshapes what is compacted under
/// it, `aliases` being the core term aliases of the same context.
#[must_use]
pub fn container_terms(context: &Context<IriBuf, BlankIdBuf>, aliases: &CoreTermAliases) -> ContainerTerms {
    let mut terms = ContainerTerms::none();
    for binding in context.definitions() {
        let (term, definition) = match binding {
            BindingRef::Normal(term, definition) => (term.as_str(), definition),
            BindingRef::Type(_) => continue,
        };
        let core_shape = match definition.value() {
            Some(Term::Keyword(Keyword::Nest)) => {
                terms.contain(term, TermContainer::Nest);
                continue;
            }
            Some(Term::Id(id)) => expanded_to_compact(id.as_str()) == Some(term),
            Some(Term::Keyword(_) | Term::Null) | None => false,
        };
        if core_shape || aliases.redefining_term(term).is_some() {
            continue;
        }
        if let Some(container) = reshaping_container(definition) {
            terms.contain(term, container);
        }
    }
    terms
}

/// The container `definition` names that reshapes a value compacted under its
/// term, as a reader undoes it: none for a term whose type mapping is `@json`,
/// since every value written under it is one JSON literal.
pub(crate) fn reshaping_container(definition: &NormalTermDefinition) -> Option<TermContainer> {
    let container = definition.container;
    if definition.typ == Some(Type::Json) {
        None
    } else if MAP_CONTAINERS.into_iter().any(|kind| container.contains(kind)) {
        Some(TermContainer::Map)
    } else if container.contains(ContainerKind::Set) && !container.contains(ContainerKind::List) {
        Some(TermContainer::Set)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        container_terms::container_terms,
        context_spec::ContextSpec,
        core_term_aliases::core_term_aliases,
        engine::processor::JsonLdEngine,
        test_documents::literal,
    };
    use andromeda_ngsi_ld_representation::container_terms::{ContainerTerms, TermContainer};
    use serde_json::{Value, json};

    /// The container terms of `context`, processed with the Core `@context`.
    async fn containers_of(context: &Value) -> ContainerTerms {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
        let processed = engine
            .expansion_context(&ContextSpec::from_body(literal(context)))
            .await
            .expect("the context processes");
        container_terms(processed.active(), &core_term_aliases(processed.active()))
    }

    /// A term redefining the core term it stands for keeps its container: the
    /// JSON-LD processor reads a member under it as written. A faithful term
    /// for a core term has its `@set` undone as any term's.
    #[tokio::test]
    async fn a_term_redefining_a_core_term_is_recorded_with_no_container() {
        let terms = containers_of(&json!({
            "byIndex": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@container": "@index"},
            "objs": {"@id": "https://uri.etsi.org/ngsi-ld/hasObject", "@container": "@set"},
            "vals": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@container": "@set"}
        }))
        .await;
        pretty_assertions::assert_eq!(terms.container_of("byIndex"), None);
        pretty_assertions::assert_eq!(terms.container_of("objs"), None);
        pretty_assertions::assert_eq!(terms.container_of("vals"), Some(TermContainer::Set));
    }

    #[tokio::test]
    async fn the_set_map_and_nest_terms_of_a_context_are_recorded() {
        let terms = containers_of(&json!({
            "tps": {"@id": "@type", "@container": "@set"},
            "speed": {"@id": "https://example.org/speed", "@container": "@index"},
            "n": "@nest",
            "seq": {"@id": "https://example.org/seq", "@container": "@list"}
        }))
        .await;
        pretty_assertions::assert_eq!(terms.container_of("tps"), Some(TermContainer::Set));
        pretty_assertions::assert_eq!(terms.container_of("speed"), Some(TermContainer::Map));
        pretty_assertions::assert_eq!(terms.container_of("n"), Some(TermContainer::Nest));
        pretty_assertions::assert_eq!(terms.container_of("seq"), None);
    }

    /// JSON-LD 1.1 API Expansion Algorithm step 13.6: the value of a term typed
    /// `@json` is one JSON literal, so neither `@set` nor a map container
    /// reshapes it, whether the term stands for a core term or not.
    #[tokio::test]
    async fn a_term_typed_json_is_recorded_with_no_container() {
        let terms = containers_of(&json!({
            "payload": {"@id": "https://uri.etsi.org/ngsi-ld/hasJSON", "@type": "@json", "@container": "@set"},
            "v": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@type": "@json", "@container": "@set"},
            "settings": {"@id": "https://example.org/settings", "@type": "@json", "@container": "@set"},
            "indexed": {"@id": "https://example.org/indexed", "@type": "@json", "@container": "@index"},
            "tags": {"@id": "https://example.org/tags", "@container": "@set"}
        }))
        .await;
        for term in ["payload", "v", "settings", "indexed"] {
            pretty_assertions::assert_eq!(terms.container_of(term), None, "{term}");
        }
        pretty_assertions::assert_eq!(terms.container_of("tags"), Some(TermContainer::Set));
    }

    /// The Core `@context` writes `languageMap` as an `@language` map, which
    /// is the shape clause 4.5.18 gives it.
    #[tokio::test]
    async fn the_core_context_reshapes_nothing() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
        let processed = engine.expansion_context(&ContextSpec::core_only()).await.expect("the core context processes");
        assert!(container_terms(processed.active(), &core_term_aliases(processed.active())).is_empty());
    }
}
