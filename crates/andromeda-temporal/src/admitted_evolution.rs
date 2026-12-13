//! A Temporal Evolution the clause 5.5.4 screening admitted for a create or
//! update, with the identifier of the Entity it records.

use crate::{
    error::TemporalError,
    forwarded_evolution::ForwardableEvolution,
    temporal_validation_reason::TemporalValidationReason,
    written_evolution::WrittenEvolution,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_representation::payload_budget::EntityPayloadBudget;
use std::sync::Arc;

/// A written Temporal Evolution held within the entity budget, naming the
/// `id` and at least one `type` clause 4.5.1 gives every Entity.
///
/// Only the screening constructs one, so holding one proves the evolution
/// passed it.
#[derive(Debug)]
pub struct AdmittedEvolution {
    /// The Entity the evolution records.
    entity_id: Identifier,
    /// The expanded evolution.
    evolution: WrittenEvolution,
}

impl AdmittedEvolution {
    /// Hold `evolution` to `budget` and to the identity clause 4.5.1 requires,
    /// whether a client wrote it or it was read into the model.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::PayloadBudget`] or
    /// [`TemporalError::AttributeNesting`] when it exceeds `budget`, and
    /// [`TemporalError::Validation`] when it names no `id` or no `type`.
    pub(crate) fn admitted(evolution: WrittenEvolution, budget: EntityPayloadBudget) -> Result<AdmittedEvolution, TemporalError> {
        evolution.admit_budget(budget)?;
        let document = evolution.document();
        let entity_id = document
            .id()
            .cloned() // clone: the identifier must outlive the borrow of `evolution`.
            .ok_or(TemporalError::Validation(TemporalValidationReason::EntityMissingId))?;
        if document.types().is_empty() {
            return Err(TemporalError::Validation(TemporalValidationReason::EntityMissingType));
        }
        Ok(AdmittedEvolution { entity_id, evolution })
    }

    /// The Entity the evolution records.
    #[must_use]
    pub const fn entity_id(&self) -> &Identifier {
        &self.entity_id
    }

    /// The evolution as the registrations a distributed write is forwarded to
    /// read it (clause 5.6.11.4): the expansion the screening made, shared,
    /// so nothing is expanded again for the forwarding.
    #[must_use]
    pub fn forwardable(&self) -> ForwardableEvolution {
        ForwardableEvolution::new(Arc::clone(self.evolution.document()), self.evolution.reified_scope().map(Arc::clone))
    }

    /// Whether the evolution writes any attribute (clause 5.6.11.4: "the
    /// remaining input data").
    #[must_use]
    pub fn has_attributes(&self) -> bool {
        !self.evolution.document().attributes().is_empty()
    }

    /// What the local phase of a distributed write records once the
    /// attributes proxied registrations own (clause 4.3.6.3), named by their
    /// expanded names in `claimed`, are taken out: "any remaining input data"
    /// of clause 5.6.11.4.
    ///
    /// What remains of an admitted evolution is part of it, under the same
    /// identifier and types, so it needs no admission of its own.
    #[must_use]
    pub fn without_claimed(self, claimed: &[AttributeName]) -> AdmittedEvolution {
        match claimed {
            [] => self,
            [_, ..] => AdmittedEvolution {
                entity_id: self.entity_id,
                evolution: self.evolution.without_attributes(claimed),
            },
        }
    }

    /// The identifier and the evolution, for the write that records it.
    pub(crate) fn into_parts(self) -> (Identifier, WrittenEvolution) {
        (self.entity_id, self.evolution)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        admitted_evolution::AdmittedEvolution,
        reified_scope_fixture::{admitted_scope, evolution_with_scope},
        stub_broker::{StubBroker, service},
    };
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use andromeda_ngsi_ld_model::{request_body::RequestBody, temporal::written_temporal_entity::WrittenTemporalEntity};
    use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
    use sonic_rs::json;

    fn evolution() -> WrittenTemporalEntity {
        let text = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": [
                {"type": "Property", "value": 1, "observedAt": "2025-01-01T00:00:00Z"},
                {"type": "Property", "value": 2, "observedAt": "2025-01-02T00:00:00Z"}
            ],
            "brand": [{"type": "Property", "value": "x", "observedAt": "2025-01-01T00:00:00Z"}]
        })
        .to_string();
        WrittenTemporalEntity::from_request_text(text.as_bytes(), ContextReading::keyword_spellings()).expect("a written evolution")
    }

    fn core(name: &str) -> AttributeName {
        format!("https://uri.etsi.org/ngsi-ld/default-context/{name}")
            .parse()
            .expect("a valid attribute name")
    }

    async fn admitted(written: WrittenTemporalEntity, context: &ContextSpec) -> AdmittedEvolution {
        service(StubBroker::new([]))
            .write_admission()
            .admit(written, context)
            .await
            .expect("the evolution is admitted")
    }

    /// The expanded attribute names the evolution writes, in IRI order.
    fn attribute_names(admitted: &AdmittedEvolution) -> Vec<String> {
        let mut names: Vec<String> = admitted.forwardable().document().attributes().keys().map(ToString::to_string).collect();
        names.sort_unstable();
        names
    }

    /// Clause 5.6.11.4: the registrations read the evolution the screening
    /// expanded, which is the document its written form expands to.
    #[tokio::test]
    async fn the_forwardable_evolution_of_an_admitted_one_is_what_its_written_form_expands_to() {
        let context = ContextSpec::core_only();
        let forwardable = admitted(evolution(), &context).await.forwardable();
        let expanded = service(StubBroker::new([]))
            .forwardable_document(&evolution(), &context)
            .await
            .expect("the evolution expands");
        pretty_assertions::assert_eq!(forwardable.document(), expanded.document());
        assert!(forwardable.scope_history().is_none());
    }

    /// Clause 4.5.6: a reified Scope is forwarded as the instances the
    /// screening expanded.
    #[tokio::test]
    async fn the_forwardable_evolution_of_an_admitted_one_carries_its_reified_scope() {
        let context = ContextSpec::core_only();
        let forwardable = admitted(evolution_with_scope(&admitted_scope()), &context).await.forwardable();
        let expanded = service(StubBroker::new([]))
            .forwardable_document(&evolution_with_scope(&admitted_scope()), &context)
            .await
            .expect("the evolution expands");
        pretty_assertions::assert_eq!(forwardable.scope_history(), expanded.scope_history());
        assert!(forwardable.scope_history().is_some());
    }

    /// Clause 5.6.11.4: the local phase keeps what proxied registrations did
    /// not claim, named by expanded names, and nothing when they claimed it
    /// all.
    #[tokio::test]
    async fn the_attributes_a_proxied_registration_claimed_leave_the_admitted_evolution() {
        let context = ContextSpec::core_only();
        let untouched = admitted(evolution(), &context).await.without_claimed(&[]);
        pretty_assertions::assert_eq!(attribute_names(&untouched), vec![core("brand").to_string(), core("speed").to_string()]);

        let narrowed = admitted(evolution(), &context).await.without_claimed(&[core("speed")]);
        assert!(narrowed.has_attributes());
        pretty_assertions::assert_eq!(attribute_names(&narrowed), vec![core("brand").to_string()]);
        pretty_assertions::assert_eq!(narrowed.entity_id().as_str(), "urn:ngsi-ld:Vehicle:1");

        let emptied = admitted(evolution(), &context).await.without_claimed(&[core("speed"), core("brand")]);
        assert!(!emptied.has_attributes());
    }

    /// Clause 5.6.11.4: a registration claims an attribute by the expanded
    /// name the request's context gives its written term.
    #[tokio::test]
    async fn an_attribute_a_registration_claimed_by_the_name_the_request_context_expands_leaves_the_admitted_evolution() {
        let spec = ContextSpec::from_body(JsonLiteral::admit(&json!({"spd": "https://example.org/speed"}).to_string()).expect("an admissible context"));
        let text = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "brand": [{"type": "Property", "value": "x", "observedAt": "2025-01-01T00:00:00Z"}],
            "spd": [{"type": "Property", "value": 1, "observedAt": "2025-01-01T00:00:00Z"}]
        })
        .to_string();
        let written = WrittenTemporalEntity::from_request_text(text.as_bytes(), ContextReading::keyword_spellings()).expect("a written evolution");
        let speed: AttributeName = "https://example.org/speed".parse().expect("a valid attribute name");

        let remainder = admitted(written, &spec).await.without_claimed(&[speed]);

        pretty_assertions::assert_eq!(attribute_names(&remainder), vec![core("brand").to_string()]);
    }
}
