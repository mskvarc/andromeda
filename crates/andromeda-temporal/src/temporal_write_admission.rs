//! The clause 5.5.4 screening a Temporal Evolution a client creates or updates
//! (clause 5.6.11) passes before the operation reads or writes anything.
//!
//! The screening expands the evolution under the request's context, holds it
//! to the budget an entity is admitted under, and requires the `id` and `type`
//! clause 4.5.1 gives every Entity. It holds nothing that reaches the store,
//! so a request is judged by it before the tenant it names is provisioned.

use crate::{admitted_evolution::AdmittedEvolution, error::TemporalError, written_evolution::WrittenEvolution};
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_expansion::entity_expansion::EntityExpansion;
use andromeda_ngsi_ld_model::temporal::written_temporal_entity::WrittenTemporalEntity;
use andromeda_ngsi_ld_representation::payload_budget::EntityPayloadBudget;
use andromeda_telemetry::temporal::{self, TemporalOperation};

/// The screening of a written Temporal Evolution, with what it reads.
pub struct TemporalWriteAdmission {
    /// Expands a written evolution against the request context.
    engine: JsonLdEngine,
    /// The budget a written evolution is admitted under, the one the Core API
    /// admits an entity under.
    payload_budget: EntityPayloadBudget,
}

impl TemporalWriteAdmission {
    /// The screening expanding with `engine` and admitting an evolution within
    /// `payload_budget`.
    #[must_use]
    pub const fn new(engine: JsonLdEngine, payload_budget: EntityPayloadBudget) -> TemporalWriteAdmission {
        TemporalWriteAdmission { engine, payload_budget }
    }

    /// The JSON-LD processor a written evolution is expanded with, which also
    /// admits the request's user `@context` (clause 5.5.7).
    #[must_use]
    pub const fn engine(&self) -> &JsonLdEngine {
        &self.engine
    }

    /// The budget a written evolution is admitted under.
    #[must_use]
    pub const fn payload_budget(&self) -> EntityPayloadBudget {
        self.payload_budget
    }

    /// Screen the Temporal Evolution `payload` under `context` for a create or
    /// update (clause 5.6.11.4). A refusal is counted as a failed create or
    /// update; an admitted evolution is counted by the write that records it.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Validation`] when the payload is no Temporal
    /// Evolution the model admits, carries no `id` or no `type` (clause
    /// 4.5.1), puts a `unitCode` on an attribute family clause 4.5.2 defines
    /// without one, or carries a `GeoProperty` whose geometry is unusable
    /// (clause 4.7); [`TemporalError::PayloadBudget`] and
    /// [`TemporalError::AttributeNesting`] when it exceeds the budget an
    /// entity is admitted under; and [`TemporalError::JsonLd`] when the
    /// payload cannot be expanded against `context`.
    pub async fn admit(&self, payload: WrittenTemporalEntity, context: &ContextSpec) -> Result<AdmittedEvolution, TemporalError> {
        let timer = temporal::start(TemporalOperation::CreateOrUpdate);
        let admitted = self.admitted(payload, context).await;
        if admitted.is_err() {
            timer.finish_result(&admitted);
        }
        admitted
    }

    /// The screening of [`TemporalWriteAdmission::admit`], uncounted.
    async fn admitted(&self, payload: WrittenTemporalEntity, context: &ContextSpec) -> Result<AdmittedEvolution, TemporalError> {
        let expansion = EntityExpansion::prepare(&self.engine, context)
            .await?
            .bounded_by(self.payload_budget.json_values)
            .holding_geometries_to(self.payload_budget.geometry_positions);
        let evolution = WrittenEvolution::expand(&expansion, payload, self.payload_budget.geometry_positions).await?;
        AdmittedEvolution::admitted(evolution, self.payload_budget)
    }
}

#[cfg(test)]
mod tests {
    use crate::{error::TemporalError, temporal_validation_reason::TemporalValidationReason, temporal_write_admission::TemporalWriteAdmission};
    use andromeda_configuration::schema::request_limits::RequestLimitsConfig;
    use andromeda_entity::configured_policy::payload_budget;
    use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
    use andromeda_ngsi_ld_model::{request_body::RequestBody, temporal::written_temporal_entity::WrittenTemporalEntity};
    use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
    use andromeda_telemetry::{error::TelemetryError, names::TEMPORAL_OPERATIONS_TOTAL, recorder::TelemetryRecorder};
    use sonic_rs::{Value, json};
    use tokio::runtime::Builder;

    /// The admission standing alone, built from nothing that reaches a store,
    /// as the one a request naming a tenant not provisioned yet is judged by.
    fn storeless_admission() -> TemporalWriteAdmission {
        TemporalWriteAdmission::new(
            JsonLdEngine::builder().allow_remote(false).build().expect("the offline JSON-LD engine builds"),
            payload_budget(&RequestLimitsConfig::default()),
        )
    }

    fn written(payload: &Value) -> WrittenTemporalEntity {
        WrittenTemporalEntity::from_request_text(payload.to_string().as_bytes(), ContextReading::keyword_spellings()).expect("the evolution decodes")
    }

    /// Clause 4.5.1: an Entity carries a `type`, so an evolution naming none
    /// is refused before anything is read.
    #[tokio::test]
    async fn an_admission_without_a_store_refuses_an_evolution_naming_no_type() {
        let refused = storeless_admission()
            .admit(
                written(&json!({"id": "urn:ngsi-ld:Vehicle:1", "speed": [{"type": "Property", "value": 1, "observedAt": "2026-01-01T00:00:00Z"}]})),
                &ContextSpec::core_only(),
            )
            .await
            .expect_err("an evolution without a type is refused");
        assert!(
            matches!(refused, TemporalError::Validation(TemporalValidationReason::EntityMissingType)),
            "{refused:?}"
        );
    }

    /// Clause 4.5.1: an Entity carries an `id`, so an evolution naming none is
    /// refused before anything is read.
    #[tokio::test]
    async fn an_admission_without_a_store_refuses_an_evolution_naming_no_id() {
        let refused = storeless_admission()
            .admit(
                written(&json!({"type": "Vehicle", "speed": [{"type": "Property", "value": 1, "observedAt": "2026-01-01T00:00:00Z"}]})),
                &ContextSpec::core_only(),
            )
            .await
            .expect_err("an evolution without an id is refused");
        assert!(
            matches!(refused, TemporalError::Validation(TemporalValidationReason::EntityMissingId)),
            "{refused:?}"
        );
    }

    /// A refused create or update is counted once, by the admission that
    /// refuses it; an admitted one is left to the write that records it, so a
    /// request judged twice (before and after its tenant is provisioned) is
    /// never counted twice.
    #[test]
    fn a_refused_evolution_is_counted_as_a_failed_create_and_an_admitted_one_is_not_counted() -> Result<(), TelemetryError> {
        let recorder = TelemetryRecorder::detached()?;
        let runtime = Builder::new_current_thread().enable_all().build().expect("a test runtime");
        let admission = storeless_admission();
        recorder.record_locally(|| {
            runtime.block_on(async {
                let refused = admission
                    .admit(
                        written(&json!({"id": "urn:ngsi-ld:Vehicle:1", "speed": [{"type": "Property", "value": 1, "observedAt": "2026-01-01T00:00:00Z"}]})),
                        &ContextSpec::core_only(),
                    )
                    .await;
                assert!(refused.is_err(), "an evolution without a type is refused");
                admission
                    .admit(
                        written(&json!({
                            "id": "urn:ngsi-ld:Vehicle:1",
                            "type": "Vehicle",
                            "speed": [{"type": "Property", "value": 1, "observedAt": "2026-01-01T00:00:00Z"}]
                        })),
                        &ContextSpec::core_only(),
                    )
                    .await
                    .expect("a valid evolution is admitted");
            });
        });
        let rendered = recorder.render();
        assert!(
            rendered.contains(&format!("{TEMPORAL_OPERATIONS_TOTAL}{{operation=\"create-or-update\",outcome=\"error\"}} 1")),
            "{rendered}"
        );
        assert!(!rendered.contains("operation=\"create-or-update\",outcome=\"ok\""), "{rendered}");
        Ok(())
    }

    #[tokio::test]
    async fn an_admission_without_a_store_admits_a_valid_evolution_with_its_identifier() {
        let admitted = storeless_admission()
            .admit(
                written(&json!({
                    "id": "urn:ngsi-ld:Vehicle:1",
                    "type": "Vehicle",
                    "speed": [{"type": "Property", "value": 1, "observedAt": "2026-01-01T00:00:00Z"}]
                })),
                &ContextSpec::core_only(),
            )
            .await
            .expect("a valid evolution is admitted");
        pretty_assertions::assert_eq!(admitted.entity_id().as_str(), "urn:ngsi-ld:Vehicle:1");
    }
}
