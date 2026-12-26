//! A query's entity constraints with their type selections expanded, as the
//! registration preselect reads them (clause 5.12).
//!
//! Registrations hold the types they cover expanded, so each constraint of the
//! union a client asked for (clause 5.2.33) is matched with its clause 4.17
//! type selection expanded under the request context, whatever its shape.

use crate::error::FederationError;
use andromeda_jsonld::{
    engine::{processor::JsonLdEngine, term_lookup::PreparedTermContext},
    term_expansion::ContextualExpander,
};
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_query::{
    csr::expanded_entity_specification::ExpandedEntitySpecification,
    entity_constraint::EntityConstraint,
    entity_constraint_expansion::expand_entity_constraints,
    name_stage::{Expanded, Written},
};

/// The constraints of one read, each compiled with its type selection expanded.
pub(crate) struct ExpandedConstraints {
    /// The compiled constraints, in the order the client wrote them.
    constraints: Vec<EntityConstraint<Expanded>>,
}

impl ExpandedConstraints {
    /// Compile every constraint under `context`.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Query`] when a type selection has a term
    /// that cannot be expanded against the request context.
    pub(crate) async fn expand(
        engine: &JsonLdEngine,
        context: &PreparedTermContext,
        constraints: &[EntityConstraint<Written>],
    ) -> Result<ExpandedConstraints, FederationError> {
        let constraints = expand_entity_constraints(constraints, &ContextualExpander::new(engine, context)).await?;
        Ok(ExpandedConstraints { constraints })
    }

    /// Whether one of the constraints admits an entity `id` of the types `types`, given
    /// by their IRIs.
    pub(crate) fn admit(&self, id: &Identifier, types: &[EntityTypeName]) -> bool {
        self.constraints.iter().any(|constraint| constraint.admits(id, types))
    }

    /// The clause 5.12 specification each constraint is: its expanded type, its
    /// identifiers and its identifier pattern.
    pub(crate) fn specifications(&self) -> Vec<ExpandedEntitySpecification<'_>> {
        self.constraints
            .iter()
            .map(|constraint| ExpandedEntitySpecification {
                entity_type: constraint.type_selection.as_ref(),
                ids: &constraint.ids,
                id_pattern: constraint.id_pattern.as_ref(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::{expanded_constraints::ExpandedConstraints, fixed_registration_store::offline_service};
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_ngsi_ld_query::{entity_constraint::EntityConstraint, name_stage::Written, type_selection::TypeSelection};
    use sonic_rs::json;

    fn selector(type_: &str) -> EntityConstraint<Written> {
        EntityConstraint {
            type_selection: Some(type_.parse::<TypeSelection<Written>>().expect("a valid type expression")),
            ..EntityConstraint::default()
        }
    }

    async fn specified(selectors: &[EntityConstraint<Written>]) -> Vec<Option<String>> {
        let service = offline_service(Vec::new());
        let context = ContextSpec::from_body(
            JsonLiteral::admit(&json!({"Alpha": "https://example.org/Alpha", "Beta": "https://example.org/Beta"}).to_string()).expect("an admissible literal"),
        );
        let prepared = service.engine().prepare_term_context(&context);
        let expanded = ExpandedConstraints::expand(service.engine(), &prepared, selectors)
            .await
            .expect("the selectors expand");
        expanded
            .specifications()
            .into_iter()
            .map(|specification| specification.entity_type.map(|expression| format!("{expression:?}")))
            .collect()
    }

    /// Clause 5.2.33: each selector of the union keeps its own type, and a
    /// selector naming none stays unconstrained on the type axis.
    #[tokio::test]
    async fn each_selector_keeps_its_own_expanded_type() {
        let specifications = specified(&[selector("Alpha"), selector("Beta"), EntityConstraint::default()]).await;
        assert!(
            specifications[0].as_deref().is_some_and(|text| text.contains("https://example.org/Alpha")),
            "{specifications:?}"
        );
        assert!(
            specifications[1].as_deref().is_some_and(|text| text.contains("https://example.org/Beta")),
            "{specifications:?}"
        );
        pretty_assertions::assert_eq!(specifications[2], None);
    }

    /// Clause 4.17: an alternation or a conjunction is expanded term by term
    /// rather than dropped from the preselect.
    #[tokio::test]
    async fn a_boolean_type_expression_is_expanded_in_full() {
        let specifications = specified(&[selector("Alpha|Beta"), selector("(Alpha;Beta)")]).await;
        for specification in specifications {
            let text = specification.expect("the expression is kept");
            assert!(
                text.contains("https://example.org/Alpha") && text.contains("https://example.org/Beta"),
                "{text}"
            );
        }
    }

    #[tokio::test]
    async fn a_wildcard_type_expands_to_the_wildcard() {
        let service = offline_service(Vec::new());
        let prepared = service.engine().prepare_term_context(&ContextSpec::none());
        let selectors = [selector("*")];
        let expanded = ExpandedConstraints::expand(service.engine(), &prepared, &selectors)
            .await
            .expect("the selectors expand");
        assert!(matches!(expanded.specifications()[0].entity_type, Some(TypeSelection::Wildcard)));
    }
}
