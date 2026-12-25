//! The types Relationships declare linked Entities to be of, by which their context
//! sources are found (clauses 4.5.23.1 and 5.12).

use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine, term_expansion::ContextualExpander};
use andromeda_ngsi_ld_lexicon::{coerced_term::CoercedTerm, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_query::term_expander::TermExpander;

/// The types declared of each of `declared`, in their order, expanded under `context`,
/// the one the Relationships that declare them are compacted under. A type that does not
/// expand leads to no source and is left out.
pub(crate) async fn expanded_types(engine: &JsonLdEngine, context: &ContextSpec, declared: &[(&Identifier, &[CoercedTerm])]) -> Vec<Vec<EntityTypeName>> {
    let prepared = engine.prepare_term_context(context);
    let expander = ContextualExpander::new(engine, &prepared);
    let mut types_of_each = Vec::with_capacity(declared.len());
    for (id, terms) in declared {
        let mut types = Vec::with_capacity(terms.len());
        for term in *terms {
            match expander.expand_type(term.as_str()).await {
                Ok(iri) => types.extend(iri.as_str().parse::<EntityTypeName>()),
                Err(error) => tracing::debug!("The type {} declared of linked entity {} does not expand: {}", term, id, error),
            }
        }
        types_of_each.push(types);
    }
    types_of_each
}
