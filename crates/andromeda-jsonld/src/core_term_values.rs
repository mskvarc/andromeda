//! What the definition of a core term expands a value written under it to.
//!
//! A member written under a term that redefines a core term means what JSON-LD
//! 1.1 expansion makes of it under that term (clause 5.5.7). Read in the core
//! member's place, that meaning is one the core term itself can give a value
//! only where the core term's definition expands values to the same kind of
//! expanded value: a node reference under a type mapping of `@id` or `@vocab`
//! (JSON-LD 1.1 API, IRI Expansion), a value object under no type mapping or a
//! datatype (Value Expansion). A core term whose container or `@json` type
//! mapping shapes what it holds (a list, a language map, an index map, one JSON
//! literal) gives no other term's values that shape.

use crate::core_term_aliases::{EXPANDING_CONTAINERS, type_mapping};
use jsonld::{BlankIdBuf, Context, IriBuf, Type};
use strum::Display;

/// What a core term's definition expands a value written under it to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display)]
pub enum CoreTermValues {
    /// Node references: the core term is typed `@id` or `@vocab`.
    #[strum(to_string = "absolute IRIs")]
    References,
    /// Value objects: the core term has no type mapping, or a datatype.
    #[strum(to_string = "plain values")]
    Literals,
    /// A list, a language map, an index map or one JSON literal, or the core
    /// term has no definition in the context.
    #[strum(to_string = "values shaped by its own term")]
    Shaped,
}

/// What `core`, a core term, expands a value written under it to in
/// `context`.
#[must_use]
pub fn core_term_values(context: &Context<IriBuf, BlankIdBuf>, core: &str) -> CoreTermValues {
    let Some(definition) = context.get_normal(core) else {
        return CoreTermValues::Shaped;
    };
    if EXPANDING_CONTAINERS.into_iter().any(|kind| definition.container.contains(kind)) {
        return CoreTermValues::Shaped;
    }
    match type_mapping(definition) {
        Some(Type::Id | Type::Vocab) => CoreTermValues::References,
        Some(Type::Iri(_)) | None => CoreTermValues::Literals,
        Some(Type::Json | Type::None) => CoreTermValues::Shaped,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context_spec::ContextSpec,
        core_term_values::{CoreTermValues, core_term_values},
        engine::processor::JsonLdEngine,
    };

    /// Table 5.2.12-1 and its siblings, as the Core `@context` types them.
    #[tokio::test]
    async fn each_core_term_expands_its_values_as_its_definition_types_them() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
        let context = engine.expansion_context(&ContextSpec::core_only()).await.expect("the core context processes");
        for (core, values) in [
            ("watchedAttributes", CoreTermValues::References),
            ("datasetId", CoreTermValues::References),
            ("expiresAt", CoreTermValues::Literals),
            ("subscriptionName", CoreTermValues::Literals),
            ("notification", CoreTermValues::Literals),
            ("coordinates", CoreTermValues::Shaped),
            ("languageMap", CoreTermValues::Shaped),
            ("json", CoreTermValues::Shaped),
            ("entityIdSealed", CoreTermValues::Shaped),
        ] {
            pretty_assertions::assert_eq!(core_term_values(context.active(), core), values, "{core}");
        }
    }
}
