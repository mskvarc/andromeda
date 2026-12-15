//! The questions proxied-registration admission asks of the local Entities
//! (clauses 5.9.2.4 and 5.9.3.4), compiled into the identifier queries the
//! registration write answers them with.
//!
//! An exclusive or redirect registration declares that the broker holds no
//! local data for the footprint it registers (clause 4.3.6.3), so creating one
//! over an Entity the broker already stores is a `Conflict`. Each question is
//! an identifier-only query narrowed by `attrs` (clause 5.7.2: an Entity
//! holding at least one of the Attributes), so no Entity payload is read to
//! answer it. The questions are compiled before the write begins, so the write
//! keeps claims and local writes waiting no longer than its reads take.

use crate::{
    error::RegistrationError,
    mode_rules::{declared_attributes, named_entities},
    registration_conflict_reason::RegistrationConflictReason,
    registration_invariant::RegistrationInvariant,
};
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine, term_expansion::ContextualExpander};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::{
    entity_info::EntityInfo,
    registration::{forwarding_mode::ForwardingMode, info::RegistrationInfo},
};
use andromeda_ngsi_ld_query::{
    entity::compiled::CompiledEntityQuery,
    entity_constraint::EntityConstraint,
    entity_selection::EntitySelection,
    name_stage::Expanded,
    type_selection::expansion::expand_type_selection,
};
use iri_rs::IriBuf;

/// One question, with the reason the registration is refused for when a
/// local Entity answers it.
pub(crate) struct LocalQuestion {
    /// The identifier query a local Entity answers.
    pub(crate) query: CompiledEntityQuery,
    /// Why the registration is a `Conflict` when one does.
    pub(crate) refusal: RegistrationConflictReason,
}

/// The questions a registration in `mode` with `information` asks of the
/// local Entities: none for an inclusive or auxiliary registration, which
/// claims nothing.
///
/// # Errors
///
/// Returns [`RegistrationError`] when a registered type selection cannot be
/// expanded or a declared attribute name is not an IRI.
pub(crate) async fn local_questions(
    engine: &JsonLdEngine,
    mode: ForwardingMode,
    information: &[RegistrationInfo],
) -> Result<Vec<LocalQuestion>, RegistrationError> {
    match mode {
        ForwardingMode::Exclusive => holding_questions(information),
        ForwardingMode::Redirect => matching_questions(engine, information).await,
        ForwardingMode::Inclusive | ForwardingMode::Auxiliary => Ok(Vec::new()),
    }
}

/// The clause 5.9.2.4 exclusive rule: whether an Entity a block names by id
/// holds one of the Attributes the block declares.
fn holding_questions(information: &[RegistrationInfo]) -> Result<Vec<LocalQuestion>, RegistrationError> {
    let mut questions = Vec::new();
    for entry in information {
        let attributes = declared_attributes(entry);
        // No attribute named means none is held; an empty `attrs` would
        // instead select the Entity whatever it holds.
        if attributes.is_empty() {
            continue;
        }
        for entity_id in named_entities(entry) {
            let selector = EntityConstraint::builder()
                .ids(vec![entity_id.clone()]) // clone: the query owns the identifier it selects
                .id_pattern(None)
                .type_selection(None)
                .build();
            questions.push(LocalQuestion {
                query: identifier_query(vec![selector], &attributes)?,
                refusal: RegistrationConflictReason::EntityHoldsCoveredAttribute {
                    entity: entity_id.clone(), // clone: the refusal owns the identifier it names
                },
            });
        }
    }
    Ok(questions)
}

/// The clause 5.9.2.4 redirect rule: whether a local Entity matches a
/// selector a block registers, or any Entity when the block registers none,
/// and carries one of the Attributes the block declares, or any when it
/// declares none.
async fn matching_questions(engine: &JsonLdEngine, information: &[RegistrationInfo]) -> Result<Vec<LocalQuestion>, RegistrationError> {
    let mut questions = Vec::new();
    for entry in information {
        let attributes = declared_attributes(entry);
        let selectors = match entry.entities.as_deref() {
            Some(selectors) => {
                let mut compiled = Vec::with_capacity(selectors.len());
                for selector in selectors {
                    compiled.push(vec![compile_selector(engine, selector).await?]);
                }
                compiled
            }
            None => vec![Vec::new()],
        };
        for selector in selectors {
            questions.push(LocalQuestion {
                query: identifier_query(selector, &attributes)?,
                refusal: RegistrationConflictReason::LocalEntityMatchesRedirect,
            });
        }
    }
    Ok(questions)
}

/// One registered selector in the query form.
///
/// Registration `information` is expanded before policy sees it (clause
/// 5.5.7), so the selector's type leaves are absolute IRIs; expanding them
/// against the core context leaves them unchanged and yields the typed
/// expression the store evaluates.
async fn compile_selector(engine: &JsonLdEngine, selector: &EntityInfo) -> Result<EntityConstraint<Expanded>, RegistrationError> {
    let prepared = engine.prepare_term_context(&ContextSpec::core_only());
    let written = selector.type_.as_type_selection().ok_or(RegistrationInvariant::EntityInfoWithoutType)?;
    let type_expr = expand_type_selection(&written, &ContextualExpander::new(engine, &prepared)).await?;
    Ok(EntityConstraint::builder()
        .ids(selector.id.iter().cloned().collect())
        .id_pattern(selector.id_pattern.clone()) // clone: the query owns the pattern it selects by
        .type_selection(Some(type_expr))
        .build())
}

/// The identifier query selecting the Entities one of `selectors` admits
/// (every Entity when there is none) that hold at least one of `attributes`
/// (every Entity when there is none).
fn identifier_query(selectors: Vec<EntityConstraint<Expanded>>, attributes: &[AttributeName]) -> Result<CompiledEntityQuery, RegistrationError> {
    let attrs = attributes
        .iter()
        .map(|name| IriBuf::new(name.to_string()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(RegistrationInvariant::LocalQuestionAttributeIri)?;
    Ok(CompiledEntityQuery::builder()
        .selection(EntitySelection::builder().selectors(selectors).attrs(attrs).build())
        .build())
}

#[cfg(test)]
mod tests {
    use crate::{local_entity_question::local_questions, registration_conflict_reason::RegistrationConflictReason};
    use andromeda_jsonld::engine::processor::JsonLdEngine;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::registration::{forwarding_mode::ForwardingMode, info::RegistrationInfo};
    use iri_rs::IriBuf;
    use sonic_rs::json;
    use std::slice;

    const VEHICLE: &str = "https://example.org/Vehicle";
    const SPEED: &str = "https://example.org/speed";
    const BRAND: &str = "https://example.org/brand";
    const V1: &str = "urn:ngsi-ld:Vehicle:V1";

    fn engine() -> JsonLdEngine {
        JsonLdEngine::builder().allow_remote(false).build().expect("engine builds")
    }

    fn info(value: &sonic_rs::Value) -> RegistrationInfo {
        sonic_rs::from_value(value).expect("valid RegistrationInfo")
    }

    fn iri(value: &str) -> IriBuf {
        IriBuf::new(value.to_owned()).expect("a valid IRI")
    }

    /// Clause 5.9.2.4: an exclusive registration asks, per Entity it names by
    /// id, whether that Entity holds one of the Attributes it declares, through
    /// one identifier query narrowed to that Entity and those Attributes.
    #[tokio::test]
    async fn an_exclusive_registration_asks_whether_each_entity_it_names_holds_a_declared_attribute() {
        let entry = info(&json!({"entities": [{"type": VEHICLE, "id": V1}], "propertyNames": [BRAND, SPEED]}));
        let questions = local_questions(&engine(), ForwardingMode::Exclusive, &[entry]).await.expect("compiles");
        let [question] = questions.as_slice() else {
            panic!("one question per named entity: {}", questions.len());
        };
        let vehicle: Identifier = V1.parse().expect("a valid identifier");
        pretty_assertions::assert_eq!(question.query.selection.selectors.len(), 1);
        pretty_assertions::assert_eq!(question.query.selection.selectors[0].ids, vec![vehicle.clone()]);
        pretty_assertions::assert_eq!(question.query.selection.attrs, vec![iri(BRAND), iri(SPEED)]);
        assert!(matches!(
            &question.refusal,
            RegistrationConflictReason::EntityHoldsCoveredAttribute { entity } if *entity == vehicle
        ));
    }

    /// No attribute named is no attribute held, so nothing is asked: an empty
    /// `attrs` would select the Entity whatever it holds.
    #[tokio::test]
    async fn an_exclusive_block_declaring_no_attribute_asks_nothing() {
        let entry = info(&json!({"entities": [{"type": VEHICLE, "id": V1}]}));
        let questions = local_questions(&engine(), ForwardingMode::Exclusive, &[entry]).await.expect("compiles");
        assert!(questions.is_empty());
    }

    /// Clause 5.9.2.4: a redirect registration asks, per selector, whether a
    /// local Entity matches it, and once for the Attributes alone when a block
    /// registers no selector.
    #[tokio::test]
    async fn a_redirect_registration_asks_once_per_selector_and_once_for_attributes_alone() {
        let by_type = info(&json!({"entities": [{"type": VEHICLE}, {"type": VEHICLE, "idPattern": "urn:ngsi-ld:Vehicle:.*"}]}));
        let attributes_only = info(&json!({"propertyNames": [SPEED]}));
        let questions = local_questions(&engine(), ForwardingMode::Redirect, &[by_type, attributes_only])
            .await
            .expect("compiles");
        pretty_assertions::assert_eq!(questions.len(), 3);
        pretty_assertions::assert_eq!(
            questions.iter().map(|question| question.query.selection.selectors.len()).collect::<Vec<_>>(),
            vec![1, 1, 0]
        );
        assert!(questions[0].query.selection.selectors[0].type_selection.is_some());
        assert!(questions[1].query.selection.selectors[0].id_pattern.is_some());
        pretty_assertions::assert_eq!(questions[2].query.selection.attrs, vec![iri(SPEED)]);
        assert!(
            questions
                .iter()
                .all(|question| matches!(question.refusal, RegistrationConflictReason::LocalEntityMatchesRedirect))
        );
    }

    #[tokio::test]
    async fn inclusive_and_auxiliary_registrations_ask_nothing() {
        let entry = info(&json!({"entities": [{"type": VEHICLE, "id": V1}], "propertyNames": [SPEED]}));
        for mode in [ForwardingMode::Inclusive, ForwardingMode::Auxiliary] {
            let questions = local_questions(&engine(), mode, slice::from_ref(&entry)).await.expect("compiles");
            assert!(questions.is_empty(), "{mode}");
        }
    }
}
