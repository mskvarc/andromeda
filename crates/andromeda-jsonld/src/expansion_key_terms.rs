//! The terms of a processed context that decide which keys of a value written
//! under it JSON-LD expansion keeps.
//!
//! A term aliasing a keyword stands for it wherever it is written as a key
//! (JSON-LD 1.1 section 4.1.6). A term whose container is `@language` keys its
//! value by language tags, and one whose container is `@index`, `@id` or
//! `@type`, alone or beside `@graph`, keys it by what the container names
//! (section 9.16). A term whose type mapping is `@json` holds one JSON literal
//! whatever its container, the JSON-LD 1.1 API Expansion Algorithm taking the
//! whole value under it before any container mapping is read (step 13.6). A
//! term whose IRI mapping is null, defined as null or with a null `@id`,
//! expands to nothing, so expansion drops a key written with it (step 13.3).
//! Which terms do is a property of the processed context alone, read here once
//! for every value written under it.

use andromeda_ngsi_ld_representation::expansion_key_terms::{ExpansionKeyTerms, TermReading};
use jsonld::{
    BlankIdBuf,
    ContainerKind,
    Context,
    IriBuf,
    Term,
    Type,
    context::{BindingRef, NormalTermDefinition},
};

/// The container kinds that key the value of a term by what they name.
const KEYED_CONTAINERS: [ContainerKind; 3] = [ContainerKind::Index, ContainerKind::Id, ContainerKind::Type];

/// Every term of `context` that reads otherwise than as a term when a value
/// written under it is expanded.
#[must_use]
pub fn expansion_key_terms(context: &Context<IriBuf, BlankIdBuf>) -> ExpansionKeyTerms {
    let mut terms = ExpansionKeyTerms::none();
    for binding in context.definitions() {
        let (term, definition) = match binding {
            BindingRef::Normal(term, definition) => (term.as_str(), definition),
            BindingRef::Type(_) => continue,
        };
        if let Some(reading) = reading_of(definition) {
            terms.record(term, reading);
        }
    }
    terms
}

/// How a term defined by `definition` reads, when otherwise than as a term.
fn reading_of(definition: &NormalTermDefinition) -> Option<TermReading> {
    match definition.value() {
        Some(Term::Keyword(keyword)) => return Some(TermReading::Keyword(*keyword)),
        Some(Term::Null) | None => return Some(TermReading::NullMapped),
        Some(Term::Id(_)) => {}
    }
    if definition.typ == Some(Type::Json) {
        return Some(TermReading::Literal);
    }
    let container = definition.container;
    if container.contains(ContainerKind::Language) {
        Some(TermReading::LanguageMap)
    } else if KEYED_CONTAINERS.into_iter().any(|kind| container.contains(kind)) {
        Some(TermReading::KeyedMap)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use crate::{context_spec::ContextSpec, engine::processor::JsonLdEngine, expansion_key_terms::expansion_key_terms, test_documents::literal};
    use andromeda_ngsi_ld_representation::expansion_key_terms::{ExpansionKeyTerms, TermReading};
    use jsonld::syntax::Keyword;
    use serde_json::{Value, json};

    /// The key terms of `context`, processed with the Core `@context`.
    async fn key_terms_of(context: &Value) -> ExpansionKeyTerms {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
        let processed = engine
            .expansion_context(&ContextSpec::from_body(literal(context)))
            .await
            .expect("the context processes");
        expansion_key_terms(processed.active())
    }

    /// The Core `@context` read by the processor is the table the key rule
    /// reads a value through when no context of the request's own applies.
    #[tokio::test]
    async fn the_core_context_reads_as_the_core_key_terms() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
        let processed = engine.expansion_context(&ContextSpec::core_only()).await.expect("the core context processes");
        pretty_assertions::assert_eq!(&expansion_key_terms(processed.active()), ExpansionKeyTerms::core());
    }

    /// JSON-LD 1.1 section 4.1.6: a term defined as a keyword is an alias of
    /// it.
    #[tokio::test]
    async fn a_keyword_alias_is_recorded_as_its_keyword() {
        let terms = key_terms_of(&json!({"nada": "@none", "l": "@list", "s": "@set", "speed": "https://example.org/speed"})).await;
        pretty_assertions::assert_eq!(terms.reading_of("nada"), Some(TermReading::Keyword(Keyword::None)));
        pretty_assertions::assert_eq!(terms.reading_of("l"), Some(TermReading::Keyword(Keyword::List)));
        pretty_assertions::assert_eq!(terms.reading_of("s"), Some(TermReading::Keyword(Keyword::Set)));
        pretty_assertions::assert_eq!(terms.reading_of("speed"), None);
    }

    /// JSON-LD 1.1 API, Create Term Definition step 14.1: a term defined as
    /// null, or with a null `@id`, is not used for IRI expansion, so a key
    /// written with it expands to nothing.
    #[tokio::test]
    async fn a_term_mapped_to_null_is_recorded_as_null_mapped() {
        let terms = key_terms_of(&json!({"dropped": null, "unmapped": {"@id": null}, "speed": "https://example.org/speed"})).await;
        pretty_assertions::assert_eq!(terms.reading_of("dropped"), Some(TermReading::NullMapped));
        pretty_assertions::assert_eq!(terms.reading_of("unmapped"), Some(TermReading::NullMapped));
        pretty_assertions::assert_eq!(terms.reading_of("speed"), None);
    }

    /// JSON-LD 1.1 section 9.16: a language, index, identifier or type
    /// container keys the value of its term; `@graph` alone does not.
    #[tokio::test]
    async fn a_language_or_keyed_container_term_is_recorded_as_a_map() {
        let terms = key_terms_of(&json!({
            "lm": {"@id": "https://example.org/lm", "@container": "@language"},
            "ix": {"@id": "https://example.org/ix", "@container": "@index"},
            "byId": {"@id": "https://example.org/byId", "@container": "@id"},
            "byType": {"@id": "https://example.org/byType", "@container": "@type"},
            "graphs": {"@id": "https://example.org/graphs", "@container": ["@graph", "@index"]},
            "graph": {"@id": "https://example.org/graph", "@container": "@graph"},
            "tags": {"@id": "https://example.org/tags", "@container": "@set"},
            "seq": {"@id": "https://example.org/seq", "@container": "@list"}
        }))
        .await;
        pretty_assertions::assert_eq!(terms.reading_of("lm"), Some(TermReading::LanguageMap));
        for term in ["ix", "byId", "byType", "graphs"] {
            pretty_assertions::assert_eq!(terms.reading_of(term), Some(TermReading::KeyedMap), "{term}");
        }
        for term in ["graph", "tags", "seq"] {
            pretty_assertions::assert_eq!(terms.reading_of(term), None, "{term}");
        }
    }

    /// JSON-LD 1.1 API, Expansion Algorithm step 13.6: the value of a term
    /// typed `@json` is one JSON literal before any container is read.
    #[tokio::test]
    async fn a_term_typed_json_is_a_literal_whatever_its_container() {
        let terms = key_terms_of(&json!({
            "settings": {"@id": "https://example.org/settings", "@type": "@json"},
            "indexed": {"@id": "https://example.org/indexed", "@type": "@json", "@container": "@index"},
            "many": {"@id": "https://example.org/many", "@type": "@json", "@container": "@set"}
        }))
        .await;
        for term in ["settings", "indexed", "many"] {
            pretty_assertions::assert_eq!(terms.reading_of(term), Some(TermReading::Literal), "{term}");
        }
    }
}
