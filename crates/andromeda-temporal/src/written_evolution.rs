//! The Temporal Evolution a client writes (clauses 5.6.11 and 5.6.12), from
//! its typed compact form to the written documents the write records.
//!
//! The body arrives decoded ([`WrittenTemporalEntity`]): an attribute in the
//! simplified temporal representation (clauses 4.5.9 and 5.2.20), which holds
//! its instances as `[value, instant]` pairs under its family's plural member,
//! was unfolded into the instances the pairs stand for as the body was read.
//! What is left to do here is what two shapes of a Temporal Evolution need that
//! an entity document does not hold: a reified Scope (clause 4.5.6: "a temporal
//! representation of a Property") dates the Scope paths it names, so it is
//! expanded as the attribute instances it is and recorded beside the entity
//! document, keyed by the scope IRI as the temporal representation keys it.

use crate::{
    error::TemporalError,
    reified_scope::scope_observations,
    temporal_validation_reason::TemporalValidationReason,
    unit_code_admission::admit_document_unit_codes,
};
use andromeda_context_commit::{entity_dating::EntityDating, history_record::HistoryRecord};
use andromeda_entity::{compact_geometry_admission::admit_compact_geometries, document_census::admit_entity_document};
use andromeda_ngsi_ld_entity::{
    admission::{attribute_nesting_admission::admit_document_nesting, null_sentinel_admission::NullSentinelAdmission},
    document::{EntityDocument, EntityDocumentParts, attribute_member::AttributeMember},
    entity_state::EntityState,
    history::{
        captured_state::{CapturedState, StateSource, fold_captured},
        current_state_fold::{CurrentStateFoldError, EvolutionOrigin, fold_into_current_state},
    },
    refusal::EntityRefusal,
};
use andromeda_ngsi_ld_expansion::{entity_expansion::EntityExpansion, normalization::Normalization};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, capture_mark::CaptureMark, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    attribute::instance::{Attribute, AttributeValue},
    entity::EntityPatch,
    entity_system_times::EntitySystemTimes,
    notification::SysAttrsSnapshot,
    temporal::{temporal_document::TemporalDocument, written_temporal_entity::WrittenTemporalEntity},
};
use andromeda_ngsi_ld_representation::payload_budget::EntityPayloadBudget;
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, expanded::properties as expanded_properties};
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use std::{iter, sync::Arc};

/// What a Snapshot captured an evolution with, beside its instances.
#[derive(Clone, Debug)]
struct Capture {
    /// The Entity's own clause 4.8 times.
    system_times: EntitySystemTimes,
    /// The mark of the identifiers it gives the instances no holder named.
    mark: CaptureMark,
    /// What the Entity's current state is made of.
    state: CapturedState,
}

/// A written Temporal Evolution, expanded.
#[derive(Debug)]
pub(crate) struct WrittenEvolution {
    /// The instances the evolution adds, with its identifier, types and any
    /// non-reified Scope.
    document: Arc<EntityDocument>,
    /// The reified Scope instances the evolution dates, keyed by the scope
    /// IRI; absent when it dates none.
    reified_scope: Option<Arc<EntityDocument>>,
    /// What a Snapshot captured the evolution with, whose instances then keep
    /// their clause 4.8 times; `None` where a client wrote it.
    captured: Option<Capture>,
}

impl WrittenEvolution {
    /// The evolution adding the instances of `document`, and dating the reified
    /// Scope instances of `reified_scope`, keyed by the scope IRI.
    pub(crate) const fn new(document: Arc<EntityDocument>, reified_scope: Option<Arc<EntityDocument>>) -> WrittenEvolution {
        WrittenEvolution {
            document,
            reified_scope,
            captured: None,
        }
    }

    /// Expand the Temporal Evolution `written` under `expansion`, once each
    /// `GeoProperty` geometry it holds is admitted within `geometry_positions`
    /// (clause 6.3.2): a geometry the decoding read past the limit holds no
    /// positions to expand.
    ///
    /// Clause 5.5.4 excepts the temporal evolution from its second NGSI-LD
    /// Null prohibition, so a deleted instance is written as one, but not from
    /// the third: no Property value written here holds the Null under a key.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::PayloadBudget`] when a geometry holds more
    /// positions than `geometry_positions`, [`TemporalError::JsonLd`] when the
    /// context does not resolve or the processor refuses the payload, and
    /// [`TemporalError::Validation`] when the payload is no Temporal Evolution
    /// the model admits, names an attribute by a term the core `@context`
    /// defines for itself, puts a `unitCode` on a family defined without one,
    /// writes a geospatial member as another family than `GeoProperty`, or
    /// holds the NGSI-LD Null under a key of a Property value.
    pub(crate) async fn expand(
        expansion: &EntityExpansion<'_>,
        written: WrittenTemporalEntity,
        geometry_positions: GeometryPositionLimit,
    ) -> Result<WrittenEvolution, TemporalError> {
        let (fragment, reified) = written.into_fragment();
        let document = expand_fragment(expansion, &fragment, geometry_positions).await?;
        let reified_scope = match reified {
            Some(instances) => Some(expand_reified_scope(expansion, instances).await?),
            None => None,
        };
        document.admit_attribute_names()?;
        admit_document_unit_codes(&document)?;
        document.admit_geo_members()?;
        document.admit_datatypes()?;
        document.admit_null_placements(NullSentinelAdmission::TemporalEvolution)?;
        Ok(WrittenEvolution::new(Arc::new(document), reified_scope.map(Arc::new)))
    }

    /// The evolution recording `history`, a Temporal Evolution a Snapshot
    /// captured: its Scope history, an attribute of the document under the Scope
    /// IRI, is the reified Scope it dates, and the rest is the instances it
    /// adds. The Entity and its instances keep the clause 4.8 times they were
    /// answered with, and an instance without an `instanceId` gets one of `mark`.
    /// The current state of the Entity is made of what `state` says.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Validation`] when an instance puts a
    /// `unitCode` on a family defined without one, writes a geospatial member
    /// as another family than `GeoProperty`, or holds the NGSI-LD Null under a
    /// key of a Property value.
    pub(crate) fn captured(history: TemporalDocument, state: CapturedState, mark: CaptureMark) -> Result<WrittenEvolution, TemporalError> {
        let (entity, system_times, _emptied) = history.into_parts();
        let EntityDocumentParts {
            id,
            types,
            scope,
            expires_at,
            mut attributes,
        } = entity.into_parts();
        let reified_scope = attributes
            .shift_remove_entry(expanded_properties::SCOPE.as_str())
            .map(|entry| EntityDocument::new(None, Vec::new(), None, None, IndexMap::from([entry])));
        let document = EntityDocument::new(id, types, scope, expires_at, attributes);
        admit_document_unit_codes(&document)?;
        document.admit_geo_members()?;
        document.admit_datatypes()?;
        document.admit_null_placements(NullSentinelAdmission::TemporalEvolution)?;
        Ok(WrittenEvolution {
            document: Arc::new(document),
            reified_scope: reified_scope.map(Arc::new),
            captured: Some(Capture { system_times, mark, state }),
        })
    }

    /// The current state of the Entity once the evolution is recorded at `at`,
    /// `current` being the one it has; `None` where the evolution leaves it as it
    /// is.
    ///
    /// # Errors
    ///
    /// Returns [`CurrentStateFoldError`] when the evolution would create an Entity
    /// it does not identify, or a standing instance cannot be current state.
    pub(crate) fn current_state(&self, current: Option<&EntityState>, at: DateTime<Utc>) -> Result<Option<EntityState>, CurrentStateFoldError> {
        match &self.captured {
            Some(Capture { state, .. }) => fold_captured(current, &self.document, state, at),
            None => fold_into_current_state(current, &self.document, at),
        }
    }

    /// Whether a client wrote the instances or a Snapshot captured them.
    pub(crate) const fn origin(&self) -> EvolutionOrigin {
        match self.captured {
            Some(_) => EvolutionOrigin::Captured,
            None => EvolutionOrigin::Written,
        }
    }

    /// Who dates the current state of the Entity the evolution is recorded for,
    /// `held` being the times it holds already. A capture moves none of those a
    /// holder answered: it retrieves the Entity and modifies nothing. One it gave
    /// itself, because no holder had answered it, gives way to the one the evolution
    /// was answered with.
    pub(crate) fn entity_dating(&self, held: Option<&SysAttrsSnapshot>) -> EntityDating {
        let Some(Capture { system_times, state, .. }) = &self.captured else {
            return EntityDating::Commit;
        };
        let Some(held) = held else {
            return EntityDating::Captured(*system_times);
        };
        let held = EntitySystemTimes {
            created_at: Some(held.created_at),
            modified_at: Some(held.modified_at),
            deleted_at: None,
        };
        let is_answered = |instant: &DateTime<Utc>| *instant < state.began_at;
        let answered = EntitySystemTimes {
            created_at: held.created_at.filter(is_answered),
            modified_at: held.modified_at.filter(is_answered),
            deleted_at: None,
        };
        let evolution = EntitySystemTimes {
            deleted_at: None,
            ..*system_times
        };
        let times = match state.source {
            // The times of an evolution are its own, and not those of the Entity.
            StateSource::Retrieved => answered.or(evolution),
            StateSource::FromHistory(_) => answered.spanning(evolution),
        };
        EntityDating::Captured(times.or(held))
    }

    /// The instances the evolution adds.
    pub(crate) const fn document(&self) -> &Arc<EntityDocument> {
        &self.document
    }

    /// The reified Scope instances the evolution dates, keyed by the scope
    /// IRI, when it dates any.
    pub(crate) const fn reified_scope(&self) -> Option<&Arc<EntityDocument>> {
        self.reified_scope.as_ref()
    }

    /// The evolution without the attributes named, by expanded name, in
    /// `claimed`; the Scope it dates stays, as no attribute claim names it.
    pub(crate) fn without_attributes(self, claimed: &[AttributeName]) -> WrittenEvolution {
        let mut document = Arc::unwrap_or_clone(self.document);
        document.attributes_mut().retain(|name, _| !claimed.contains(name));
        WrittenEvolution {
            document: Arc::new(document),
            ..self
        }
    }

    /// Hold the written evolution to the budget an entity is admitted under
    /// (clause 6.3.2, "Request Entity too large"), the Scope it dates included,
    /// and each of its attributes to the nesting the budget admits.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::PayloadBudget`] when either document exceeds
    /// the budget, and [`TemporalError::AttributeNesting`] when an attribute
    /// nests deeper than it admits.
    pub(crate) fn admit_budget(&self, budget: EntityPayloadBudget) -> Result<(), TemporalError> {
        admit_entity_document(budget, &self.document)?;
        self.reified_scope.iter().try_for_each(|scope| admit_entity_document(budget, scope))?;
        admit_document_nesting(budget.attribute_nesting, &self.document)?;
        Ok(())
    }

    /// The evolution addressed to `entity_id`, of the `recorded_types` its
    /// Temporal Evolution records where the written fragment names none.
    ///
    /// Clause 5.6.12.3 names the target by the request path, and clause 5.4
    /// requires a Fragment's `id` to be equal to it, so the path's identifier
    /// is the evolution's whatever the fragment wrote: an `id` naming the
    /// same Entity in another spelling, or one the admission let through,
    /// never becomes the identifier of an Entity stored under the path.
    pub(crate) fn addressed_to(self, entity_id: &Identifier, recorded_types: Vec<EntityTypeName>) -> WrittenEvolution {
        let EntityDocumentParts {
            id: _,
            types,
            scope,
            expires_at,
            attributes,
        } = Arc::unwrap_or_clone(self.document).into_parts();
        let id = Some(entity_id.clone());
        let types = if types.is_empty() { recorded_types } else { types };
        WrittenEvolution {
            document: Arc::new(EntityDocument::new(id, types, scope, expires_at, attributes)),
            ..self
        }
    }

    /// The history the write records: every instance the evolution adds, and
    /// the Scope instances it dates.
    pub(crate) fn history(&self) -> Vec<HistoryRecord> {
        let record = |added: &Arc<EntityDocument>| match &self.captured {
            None => HistoryRecord::EvolutionInstances(Arc::clone(added)),
            Some(Capture { mark, .. }) => HistoryRecord::CapturedInstances(Arc::clone(added), *mark),
        };
        iter::once(&self.document).chain(&self.reified_scope).map(record).collect()
    }
}

/// Expand the compact fragment of a written Temporal Evolution under
/// `expansion`, once each `GeoProperty` geometry it holds is admitted within
/// `geometry_positions` (clause 6.3.2, "Request Entity too large"): a geometry
/// the request decoding read past the limit holds no positions to expand, and
/// one within it is counted before the expansion copies it.
///
/// # Errors
///
/// Returns [`TemporalError::PayloadBudget`] naming the first attribute, as
/// written, whose geometry holds more positions than `geometry_positions`,
/// and [`TemporalError::JsonLd`] when the processor refuses the fragment.
pub(crate) async fn expand_fragment(
    expansion: &EntityExpansion<'_>,
    fragment: &EntityPatch<AttributeValue>,
    geometry_positions: GeometryPositionLimit,
) -> Result<EntityDocument, TemporalError> {
    admit_compact_geometries(geometry_positions, fragment.attribute_members())?;
    Ok(expansion.entity_patch(fragment, Normalization::Entity).await?)
}

/// Expand each reified Scope instance as the attribute instance it is, into a
/// document holding them under the scope IRI alone, refusing an instance that
/// states no Scope or carries a member clause 4.5.6 does not give it.
pub(crate) async fn expand_reified_scope(expansion: &EntityExpansion<'_>, instances: Vec<Attribute>) -> Result<EntityDocument, TemporalError> {
    let written_name = compact_properties::SCOPE
        .parse::<AttributeName>()
        .map_err(|source| TemporalError::from(TemporalValidationReason::AttributeName { source }))?;
    let mut expanded = Vec::with_capacity(instances.len());
    for instance in instances {
        let member = AttributeValue::Single(Box::new(instance));
        let instance = expansion.attribute(&written_name, &member).await?.into_parts().1;
        scope_observations(&instance).map_err(|refusal| TemporalError::from(EntityRefusal::Scope(refusal)))?;
        expanded.push(instance);
    }
    let scope = expanded_properties::SCOPE
        .as_str()
        .parse::<AttributeName>()
        .map_err(|source| TemporalError::from(TemporalValidationReason::AttributeName { source }))?;
    Ok(EntityDocument::new(
        None,
        Vec::new(),
        None,
        None,
        IndexMap::from([(scope, AttributeMember::Instances(expanded))]),
    ))
}

#[cfg(test)]
mod tests {
    use crate::{
        error::TemporalError,
        reified_scope_fixture::admitted_scope,
        temporal_validation_reason::TemporalValidationReason,
        written_evolution::WrittenEvolution,
    };
    use andromeda_configuration::schema::request_limits::RequestLimitsConfig;
    use andromeda_entity::configured_policy::payload_budget;
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
    use andromeda_ngsi_ld_entity::{document::EntityDocument, refusal::EntityRefusal};
    use andromeda_ngsi_ld_expansion::entity_expansion::EntityExpansion;
    use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
    use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
    use andromeda_ngsi_ld_model::{
        bounded_read_failure::BoundedReadFailure,
        request_body::{DecodeBounds, RequestBody, read_within_bounds},
        temporal::written_temporal_entity::{WrittenScope, WrittenTemporalEntity},
    };
    use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
    use andromeda_ngsi_ld_representation::{
        attribute_nesting::AttributeNestingLimit,
        compact_node::context_reading::ContextReading,
        payload_budget::{EntityPayloadBudget, GeometryOwner, PayloadBudgetExceeded},
    };
    use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
    use indexmap::IndexMap;
    use sonic_rs::{JsonValueMutTrait, Value, json};
    use std::{num::NonZeroUsize, sync::Arc};

    fn identifier(raw: &str) -> Identifier {
        raw.parse().expect("valid identifier")
    }

    /// The evolution a Fragment naming `id` writes, holding no instance.
    fn written(id: Option<Identifier>) -> WrittenEvolution {
        WrittenEvolution::new(Arc::new(EntityDocument::new(id, Vec::new(), None, None, IndexMap::new())), None)
    }

    /// Clause 5.6.12.3: the request path names the target Temporal Evolution
    /// when the Fragment names none.
    #[test]
    fn the_path_names_the_evolution_the_fragment_names_none() {
        let path = identifier("urn:ngsi-ld:Vehicle:1");
        let addressed = written(None).addressed_to(&path, Vec::new());
        pretty_assertions::assert_eq!(addressed.document().id(), Some(&path));
    }

    /// Clauses 5.4 and 5.6.12.3: the target is the path's, whatever the
    /// Fragment names, so a written `id` can never become the identifier of
    /// an Entity stored under the path.
    #[test]
    fn the_path_names_the_evolution_whatever_the_fragment_names() {
        let path = identifier("urn:ngsi-ld:Vehicle:1");
        let addressed = written(Some(identifier("urn:ngsi-ld:Vehicle:2"))).addressed_to(&path, Vec::new());
        pretty_assertions::assert_eq!(addressed.document().id(), Some(&path));
    }

    /// The evolution a Fragment of `types` writes, holding no instance.
    fn written_of(types: &[&str]) -> WrittenEvolution {
        let types = types.iter().map(|raw| raw.parse().expect("a valid type")).collect();
        WrittenEvolution::new(Arc::new(EntityDocument::new(None, types, None, None, IndexMap::new())), None)
    }

    /// The types of `evolution`'s document, as written.
    fn types_of(evolution: &WrittenEvolution) -> Vec<&str> {
        evolution.document().types().iter().map(EntityTypeName::as_str).collect()
    }

    /// Clause 5.6.12.4 adds a type only when the Fragment includes one: a
    /// Fragment naming none is the Temporal Evolution under the types it is
    /// recorded under.
    #[test]
    fn a_fragment_naming_no_type_takes_the_recorded_types() {
        let recorded = vec!["https://example.org/Vehicle".parse().expect("a valid type")];
        let addressed = written_of(&[]).addressed_to(&identifier("urn:ngsi-ld:Vehicle:1"), recorded);
        pretty_assertions::assert_eq!(types_of(&addressed), ["https://example.org/Vehicle"]);
    }

    /// Clause 5.6.12.4: a Fragment naming types states the types it adds, and
    /// the store adds the ones the Temporal Evolution lacks to its list, so
    /// the recorded types are not copied into what the write states.
    #[test]
    fn a_fragment_naming_types_states_its_own_types() {
        let recorded = vec!["https://example.org/Vehicle".parse().expect("a valid type")];
        let addressed = written_of(&["https://example.org/Car"]).addressed_to(&identifier("urn:ngsi-ld:Vehicle:1"), recorded);
        pretty_assertions::assert_eq!(types_of(&addressed), ["https://example.org/Car"]);
    }

    /// A Temporal Evolution is held to the attribute nesting a Core write is:
    /// an attribute at the limit is admitted, one level deeper is refused
    /// naming the attribute.
    #[test]
    fn an_evolution_is_admitted_at_the_nesting_limit_and_refused_one_level_past_it() {
        const NESTED_ATTRIBUTE: &str = "https://example.org/nested";

        // A Property of a scalar carrying a chain of `levels` sub-attributes,
        // each a Property of a scalar, as the stored expanded document holds it.
        let evolution = |levels| {
            let property = |inner: Option<Value>| {
                let mut instance = json!({
                    "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                    "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 1}],
                    "https://uri.etsi.org/ngsi-ld/createdAt": [{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": "2026-01-01T00:00:00Z"}],
                    "https://uri.etsi.org/ngsi-ld/modifiedAt": [{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": "2026-01-01T00:00:00Z"}],
                });
                if let (Some(members), Some(inner)) = (instance.as_object_mut(), inner) {
                    members.insert("https://example.org/inner", json!([inner]));
                }
                instance
            };
            let chain = (0..levels).fold(property(None), |inner, _| property(Some(inner)));
            let stored = json!([{"@id": "urn:ngsi-ld:NestingProbe:1", "@type": ["https://example.org/NestingProbe"], NESTED_ATTRIBUTE: [chain]}]);
            let document = EntityDocument::from_slice(&sonic_rs::to_vec(&stored).expect("JSON")).expect("a written document");
            WrittenEvolution::new(Arc::new(document), None)
        };
        let budget = payload_budget(&RequestLimitsConfig::default());
        assert!(evolution(32).admit_budget(budget).is_ok());
        let refused = evolution(33).admit_budget(budget).expect_err("33 levels pass the default limit of 32");
        let TemporalError::AttributeNesting(exceeded) = refused else {
            panic!("refused for its nesting: {refused}");
        };
        pretty_assertions::assert_eq!(exceeded.attribute.as_str(), NESTED_ATTRIBUTE);
    }

    /// Expand `written` as a client's Temporal Evolution under the default
    /// payload budget, against the core context and a `settings` term coerced
    /// to `@json`.
    async fn expanded_from(written: WrittenTemporalEntity) -> Result<WrittenEvolution, TemporalError> {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("build engine");
        let context = ContextSpec::from_body(
            JsonLiteral::admit(&json!({"settings": {"@id": "https://example.org/settings", "@type": "@json"}}).to_string()).expect("an admissible literal"),
        );
        let expansion = EntityExpansion::prepare(&engine, &context).await.expect("the context resolves");
        let budget = payload_budget(&RequestLimitsConfig::default());
        WrittenEvolution::expand(&expansion, written, budget.geometry_positions).await
    }

    /// Expand `payload` as a client's Temporal Evolution, read without a
    /// position limit.
    async fn expanded(payload: Value) -> Result<WrittenEvolution, TemporalError> {
        let written = WrittenTemporalEntity::from_request_text(payload.to_string().as_bytes(), ContextReading::keyword_spellings())
            .expect("a written Temporal Evolution");
        expanded_from(written).await
    }

    /// One observation of `config` written as `instance`, observed once.
    fn evolution_of(instance: &Value) -> Value {
        let mut observed = instance.clone();
        observed["observedAt"] = json!("2024-01-01T00:00:00Z");
        json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "config": [observed]})
    }

    /// Clause 5.5.4 excepts the temporal evolution from the second NGSI-LD
    /// Null prohibition only: the Null under a key of a structured value, of a
    /// JSON literal in a value, and of a `JsonProperty` is refused.
    #[tokio::test]
    async fn a_temporal_evolution_refuses_a_null_under_a_key_of_a_property_value() {
        for instance in [
            json!({"type": "Property", "value": {"street": "x", "country": "urn:ngsi-ld:null"}}),
            json!({"type": "Property", "value": {"settings": {"a": 1, "b": "urn:ngsi-ld:null"}}}),
            json!({"type": "Property", "value": {"@type": "@json", "@value": {"b": "urn:ngsi-ld:null"}}}),
            json!({"type": "JsonProperty", "json": {"b": "urn:ngsi-ld:null"}}),
        ] {
            let refused = expanded(evolution_of(&instance))
                .await
                .expect_err("the third prohibition has no temporal exception");
            assert!(
                matches!(
                    refused,
                    TemporalError::Validation(TemporalValidationReason::Representation(EntityRefusal::NestedNullValue { .. }))
                ),
                "{instance}: {refused:?}"
            );
        }
    }

    /// Clauses 4.5.7 and 5.5.4: an instance whose value is the Null and which
    /// carries `deletedAt` is the representation of a deletion, written beside
    /// an observation of the same attribute.
    #[tokio::test]
    async fn a_temporal_evolution_admits_a_deleted_instance_dated_beside_an_observation() {
        let observed = json!({"type": "Property", "value": 1, "observedAt": "2024-01-01T00:00:00Z"});
        let deleted = json!({"type": "Property", "value": "urn:ngsi-ld:null", "observedAt": "2024-01-02T00:00:00Z", "deletedAt": "2024-01-02T00:00:00Z"});
        let payload = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "config": [observed, deleted]});
        let evolution = expanded(payload).await.expect("a dated deletion is the temporal representation of a deletion");
        evolution
            .current_state(None, chrono::Utc::now())
            .expect("the fold takes the deletion beside the observation");
    }

    /// Clause 4.5.6: a reified Scope carrying only the four Temporal
    /// Properties beside its `value` is the history the write dates.
    #[tokio::test]
    async fn a_reified_scope_carrying_the_four_temporal_properties_is_admitted() {
        let payload = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "scope": admitted_scope()});
        let evolution = expanded(payload)
            .await
            .expect("the four Temporal Properties are a reified Scope's sub-Properties");
        let scope = evolution.reified_scope.expect("the Scope history is carried");
        pretty_assertions::assert_eq!(scope.attributes()[expanded_properties::SCOPE.as_str()].instances().len(), 2);
    }

    /// The deleted instance clause 5.5.4 lets a temporal evolution represent
    /// is still written.
    #[tokio::test]
    async fn a_temporal_evolution_admits_a_deleted_instance() {
        expanded(evolution_of(&json!({"type": "Property", "value": "urn:ngsi-ld:null"})))
            .await
            .expect("a deleted instance is the temporal representation of a deletion");
    }

    /// Clause 5.2.20 makes the Temporal Evolution of an Entity the datatype of
    /// clause 5.2.4, whose Table 5.2.4-1 types the three geospatial members as
    /// `GeoProperty`.
    #[tokio::test]
    async fn a_temporal_evolution_refuses_a_geospatial_member_written_as_a_property() {
        for member in ["location", "observationSpace", "operationSpace"] {
            let observed = json!({"type": "Property", "value": "somewhere", "observedAt": "2024-01-01T00:00:00Z"});
            let payload = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", member: [observed]});
            let refused = expanded(payload).await.expect_err("a Property is no GeoProperty");
            assert!(
                matches!(
                    refused,
                    TemporalError::Validation(TemporalValidationReason::Representation(EntityRefusal::NotAGeoProperty { .. }))
                ),
                "{member}: {refused:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_temporal_evolution_admits_observed_and_deleted_geo_property_locations() {
        let observed = json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [13.4, 52.5]}, "observedAt": "2024-01-01T00:00:00Z"});
        let deleted = json!({"type": "GeoProperty", "value": "urn:ngsi-ld:null", "observedAt": "2024-01-02T00:00:00Z", "deletedAt": "2024-01-02T00:00:00Z"});
        let payload = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "location": [observed, deleted]});
        expanded(payload).await.expect("GeoProperty observations and a dated deletion");
    }

    /// Clause 6.3.2: a geometry the request decoding read past the position
    /// limit is refused for its size, naming the attribute as written, before
    /// the evolution is expanded.
    #[tokio::test]
    async fn a_geometry_read_past_the_position_limit_is_refused_for_its_size_before_expansion() {
        let square = json!({"type": "Polygon", "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]]});
        let payload = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "location": [{"type": "GeoProperty", "value": square, "observedAt": "2024-01-01T00:00:00Z"}],
        });
        let bounds = DecodeBounds::new(
            GeometryPositionLimit::new(NonZeroUsize::new(4).expect("a positive limit")),
            JsonValueLimit::new(NonZeroUsize::new(1_000).expect("a positive limit")),
        );
        let written =
            read_within_bounds::<WrittenTemporalEntity>(payload.to_string().as_bytes(), ContextReading::keyword_spellings(), bounds).expect("the body decodes");
        let refused = expanded_from(written).await.expect_err("five positions are past four");
        assert!(
            matches!(
                &refused,
                TemporalError::PayloadBudget(PayloadBudgetExceeded::GeometryPositions {
                    owner: GeometryOwner::Attribute(name),
                    ..
                }) if name.as_str() == "location"
            ),
            "{refused}"
        );
    }

    /// How closely the reading of a body follows the count of the evolution
    /// it writes.
    #[derive(Clone, Copy, Debug)]
    enum Agreement {
        /// The reading charges every element what the count makes of it, so
        /// it refuses the body under exactly the limits the count does.
        Exact,
        /// The count makes values the reading cannot be certain of, so the
        /// reading refuses the body under some of the limits the count does.
        Within,
    }

    /// The instances of the evolution, the reified Scope's included.
    fn instances(written: &WrittenTemporalEntity) -> usize {
        let scope = match &written.scope {
            Some(WrittenScope::Reified(instances)) => instances.len(),
            Some(WrittenScope::Paths(_)) | None => 0,
        };
        written.attrs.values().map(Vec::len).sum::<usize>() + scope
    }

    /// `count` members of a body, each `member`, under the names `a0`, `a1`,
    /// and so on.
    fn members(count: usize, member: impl Fn(usize) -> Value) -> String {
        (0..count).map(|index| format!(r#""a{index}":{}"#, member(index))).collect::<Vec<_>>().join(",")
    }

    /// The bodies the parity of the reading with the count is shown on, each
    /// with how closely the reading follows the count of it.
    fn evolution_shapes() -> Vec<(&'static str, String, Agreement)> {
        let instant = "2030-01-01T00:00:00Z";
        let observed = |value: Value| json!({"type": "Property", "value": value, "observedAt": instant});
        let body = |members: String| format!(r#"{{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle",{members}}}"#);
        let listed = |instance: Value| body(members(1, |_| Value::from(vec![instance.clone(); 24])));
        let paired = |family: &str, plural: &str, value: Value| {
            body(members(
                1,
                |_| json!({"type": family, plural: Value::from(vec![json!([value.clone(), instant]); 24])}),
            ))
        };
        let datasets = (0..24)
            .map(|index| json!({"type": "Property", "value": index, "observedAt": instant, "datasetId": format!("urn:ngsi-ld:Dataset:{index}")}))
            .collect::<Vec<_>>();
        let own = [r#""id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","expiresAt":"2030-01-01T00:00:00Z""#; 3].join(",");
        let speeds = members(1, |_| Value::from(vec![observed(json!(1)); 24]));
        vec![
            ("instances with observedAt", listed(observed(json!(1))), Agreement::Exact),
            (
                "instances without observedAt",
                listed(json!({"type": "Property", "value": 1})),
                Agreement::Exact,
            ),
            ("pairs", paired("Property", "values", json!(1)), Agreement::Exact),
            (
                "attributes",
                body(members(12, |index| Value::from(vec![observed(json!(index))]))),
                Agreement::Exact,
            ),
            ("datasets", body(members(1, |_| Value::from(datasets.clone()))), Agreement::Exact),
            (
                "deletions",
                listed(json!({"type": "Property", "value": "urn:ngsi-ld:null", "observedAt": instant, "deletedAt": instant})),
                Agreement::Exact,
            ),
            (
                "relationships",
                listed(json!({"type": "Relationship", "object": "urn:ngsi-ld:Vehicle:2", "observedAt": instant})),
                Agreement::Exact,
            ),
            ("empty values", listed(observed(json!([]))), Agreement::Within),
            ("empty pairs", paired("Property", "values", json!([])), Agreement::Within),
            ("JSON pairs", paired("JsonProperty", "jsons", json!({"json": []})), Agreement::Within),
            ("object values", listed(observed(json!({"a": 1}))), Agreement::Within),
            ("no pairs", body(members(12, |_| json!({"type": "Property", "values": []}))), Agreement::Within),
            (
                "reified scope",
                body(format!(r#""scope":{},{speeds}"#, Value::from(vec![observed(json!("/a")); 24]))),
                Agreement::Exact,
            ),
            ("repeated members of its own", format!("{{{own},{speeds}}}"), Agreement::Exact),
            ("no type", format!(r#"{{"type":[],{speeds}}}"#), Agreement::Exact),
        ]
    }

    /// Read `text` under every limit from 1 to 200 values, and check each
    /// outcome against the count of the evolution it writes, as `agreement`
    /// says the reading follows it.
    async fn check_against_the_count(expansion: &EntityExpansion<'_>, shape: &str, text: &str, agreement: Agreement) {
        let positions = GeometryPositionLimit::new(NonZeroUsize::new(1_000).expect("a positive limit"));
        let whole = WrittenTemporalEntity::from_request_text(text.as_bytes(), expansion.context().terms().reading()).expect("the body reads");
        let elements = instances(&whole);
        let evolution = WrittenEvolution::expand(expansion, whole, positions)
            .await
            .unwrap_or_else(|error| panic!("{shape}: {error}"));
        let reading = expansion.context().terms().reading();
        let (mut refused, mut admitted) = (0, 0);
        for limit in 1..=200 {
            let values = JsonValueLimit::new(NonZeroUsize::new(limit).expect("a positive limit"));
            let counted = evolution.admit_budget(EntityPayloadBudget {
                json_values: values,
                geometry_positions: positions,
                attribute_nesting: AttributeNestingLimit::DECODABLE_CEILING,
            });
            match read_within_bounds::<WrittenTemporalEntity>(text.as_bytes(), reading, DecodeBounds::new(positions, values)) {
                Ok(read) => {
                    admitted += 1;
                    pretty_assertions::assert_eq!(instances(&read), elements, "{shape}: the reading admitted a cut body under {limit} values");
                    match agreement {
                        Agreement::Exact => assert!(
                            counted.is_ok(),
                            "{shape}: the reading admitted the body under {limit} values, and the count refuses it"
                        ),
                        Agreement::Within => {}
                    }
                }
                Err(BoundedReadFailure::OverBudget(_)) => {
                    refused += 1;
                    assert!(
                        counted.is_err(),
                        "{shape}: the reading refused the body under {limit} values, and the count admits it"
                    );
                }
                Err(BoundedReadFailure::Unreadable(error)) => panic!("{shape}: {error}"),
            }
        }
        assert!(refused > 0 && admitted > 0, "{shape}: the limits tried both refuse and admit the body");
    }

    /// Clause 6.3.2: the reading of an evolution charges each element no more
    /// values than the count of the documents the write records makes of it,
    /// the reified Scope counted as a document of its own, so a body the
    /// reading refuses over the entity value limit is one the count refuses,
    /// under every limit, and a body it admits is read whole. For the
    /// instances and pairs of a Property value, the reading charges what the
    /// count makes and refuses exactly what it refuses.
    #[tokio::test]
    async fn a_body_the_reading_refuses_is_one_the_count_refuses() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
        let expansion = EntityExpansion::prepare(&engine, &ContextSpec::core_only())
            .await
            .expect("the core context processes");
        for (shape, text, agreement) in evolution_shapes() {
            check_against_the_count(&expansion, shape, &text, agreement).await;
        }
    }
}
