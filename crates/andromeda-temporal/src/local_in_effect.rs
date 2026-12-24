//! The Scopes this broker holds in effect in the window of a temporal query, for each
//! entity a Context Source contributed to (clauses 4.18 and 5.7.4.4).
//!
//! The local part is one of the parts whose Scope events are merged before the
//! scope filter of a split query judges them, so it is read into the same document a
//! source's answer is, every instance carrying the system times a window on
//! `createdAt` or `modifiedAt` places it by.
//!
//! A query without a scope filter selects its entities by their Attribute instances,
//! so a part without one in the window is none of its answer. The Scope of that part
//! is the entity's all the same, and is answered with what the sources have of it.

use crate::{error::TemporalError, port::read_scope::ScopeReach, query_reading::QueryReading, service::TemporalService, temporal_invariant::TemporalInvariant};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    entity_system_times::EntitySystemTimes,
    temporal::{
        TemporalHistoryRow,
        temporal_document::{MergeMode, TemporalDocument},
        temporal_history::TemporalHistory,
    },
};
use andromeda_ngsi_ld_query::{
    projection::attrs_selection::AttrsAdmission,
    split_filter::SplitFilter,
    temporal::{compiled::CompiledTemporalQuery, window::TemporalWindow},
};
use andromeda_ngsi_ld_render::temporal::{entity::leave_out_repeated_removal_instant, history_row::neutral_row_to_instance};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};

/// The Scope events this broker holds of each contributed entity in effect in a
/// split query's window.
#[derive(Debug, Default)]
pub struct LocalInEffect {
    /// The Scope events of each entity holding any, by entity.
    parts: HashMap<Identifier, TemporalDocument>,
}

impl LocalInEffect {
    /// The Scope part of `entity_id`, if this broker holds one.
    #[must_use]
    pub fn part_of(&self, entity_id: &Identifier) -> Option<&TemporalDocument> {
        self.parts.get(entity_id)
    }
}

impl TemporalService {
    /// Read the Scope events this broker holds of each of `entity_ids` inside the
    /// window of `params` and the one in force when it opens. Empty when the query
    /// carries no scope filter or no Scope can be in effect in its window.
    ///
    /// The request's terms and `q` target languages are read as `reading`
    /// says.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the query does not compile, the context
    /// does not resolve, the Scope events cannot be read, or a stored row no
    /// longer reads as the instance it recorded.
    pub async fn read_local_in_effect(
        &self,
        target: &ContextTarget,
        params: &AdmittedTemporalRequest,
        reading: QueryReading<'_>,
        entity_ids: &[Identifier],
    ) -> Result<LocalInEffect, TemporalError> {
        let compiled = self.compile_temporal_query(params, reading, AttrsAdmission::ReifiedScopeAdmitted).await?;
        if !SplitFilter::of(&compiled.entities).reads_scope() {
            return Ok(LocalInEffect::default());
        }
        self.scopes_in_effect(target, &compiled, entity_ids).await
    }

    /// Give each of `entities`, the merged answer to a query, the Scopes in effect in
    /// the window of `params` that this broker holds of it, where the local read found
    /// no part of it: it is none of `held_here`. One statement reads them all, and
    /// none is sent where there is no such entity.
    ///
    /// The request's terms and `q` target languages are read as `reading`
    /// says.
    ///
    /// # Errors
    ///
    /// As for [`TemporalService::read_local_in_effect`].
    pub async fn join_scopes_held_here(
        &self,
        target: &ContextTarget,
        params: &AdmittedTemporalRequest,
        reading: QueryReading<'_>,
        held_here: &HashSet<Identifier>,
        entities: &mut [TemporalHistory],
    ) -> Result<(), TemporalError> {
        let answered = entities.iter().filter_map(TemporalHistory::id);
        // clone: the store binds the identifiers while the entities take their Scopes
        let elsewhere: Vec<Identifier> = answered.filter(|entity_id| !held_here.contains(*entity_id)).cloned().collect();
        if elsewhere.is_empty() {
            return Ok(());
        }
        let compiled = self.compile_temporal_query(params, reading, AttrsAdmission::ReifiedScopeAdmitted).await?;
        let local = self.scopes_in_effect(target, &compiled, &elsewhere).await?;
        join_scopes(entities, compiled.window, |entity_id| local.part_of(entity_id));
        Ok(())
    }

    /// The Scope events this broker holds of each of `entity_ids` in effect in the
    /// window of `compiled`; none where no Scope can be.
    ///
    /// # Errors
    ///
    /// As for [`TemporalService::read_local_in_effect`].
    async fn scopes_in_effect(
        &self,
        target: &ContextTarget,
        compiled: &CompiledTemporalQuery,
        entity_ids: &[Identifier],
    ) -> Result<LocalInEffect, TemporalError> {
        if entity_ids.is_empty() || compiled.window.scope_reach().is_none() {
            return Ok(LocalInEffect::default());
        }
        let scope = self.reader.read_scope(target, ScopeReach::Every).await?;
        let rows = self.reader.in_effect_scope(&scope, compiled, entity_ids).await?;
        let parts = rows
            .into_iter()
            .map(|(entity_id, rows)| part_document(&entity_id, rows).map(|part| (entity_id, part)))
            .collect::<Result<_, _>>()?;
        Ok(LocalInEffect { parts })
    }
}

/// Put the Scopes `scope_of` finds of each of `entities` in effect in `window` beside
/// the ones it holds, of which the one in force when the window opened ends every older
/// one. An aggregate names no Scope (clause 4.5.19.0).
pub(crate) fn join_scopes<'s>(entities: &mut [TemporalHistory], window: TemporalWindow, scope_of: impl Fn(&Identifier) -> Option<&'s TemporalDocument>) {
    for history in entities {
        let TemporalHistory::Instances(document) = history else {
            continue;
        };
        if let Some(scope) = document.id().and_then(&scope_of) {
            document.merge(scope.scope_part(), MergeMode::Inclusive, window.timeproperty);
            document.retain_valid_scope(window);
        }
    }
}

/// The document the `rows` this broker holds of `entity_id` make up, every
/// instance carrying its system times, as a split query judges a part. The part
/// names no types: the parts a source answered do. A removal is dated as the
/// evolution of the entity dates it, so that the two are told to be one.
///
/// # Errors
///
/// Returns [`TemporalInvariant::RenderedInstance`] when a stored row no longer
/// reads as the instance it recorded.
pub(crate) fn part_document(entity_id: &Identifier, rows: Vec<TemporalHistoryRow>) -> Result<TemporalDocument, TemporalError> {
    let mut instances: IndexMap<AttributeName, Vec<InstanceDocument>> = IndexMap::new();
    for mut row in rows {
        leave_out_repeated_removal_instant(&mut row);
        // clone: the name is taken before `row` is moved into the instance.
        let attribute = row.attribute_name.clone();
        let instance = neutral_row_to_instance(row).map_err(|error| TemporalError::from(TemporalInvariant::RenderedInstance(error)))?;
        instances.entry(attribute).or_default().push(instance);
    }
    let attributes = instances
        .into_iter()
        .map(|(attribute, instances)| (attribute, AttributeMember::Instances(instances)))
        .collect();
    let entity = EntityDocument::new(Some(entity_id.clone()), Vec::new(), None, None, attributes);
    Ok(TemporalDocument::new(entity, EntitySystemTimes::default(), IndexMap::new()))
}

#[cfg(test)]
mod tests {
    use crate::{
        answered_fixture::answered,
        local_in_effect::part_document,
        query_reading::QueryReading,
        stub_broker::{StubBroker, admitted, live_target, service_over, uri},
    };
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_ngsi_ld_lexicon::{
        attribute_name::AttributeName,
        attribute_type::AttributeType,
        identifier::Identifier,
        instance_identity::InstanceIdentity,
        time::date_time::NgsiLdDateTime,
        time_prop::TimeProp,
        time_rel::TimeRel,
    };
    use andromeda_ngsi_ld_model::temporal::{
        StreamExtent,
        TemporalHistoryRow,
        TemporalValue,
        evolution_instance::EvolutionInstance,
        temporal_document::TemporalDocument,
        temporal_history::TemporalHistory,
    };
    use andromeda_ngsi_ld_number::JsonNumber;
    use andromeda_ngsi_ld_query::filter::language_targeting::LanguageTargeting;
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
    use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
    use sonic_rs::json;
    use std::{collections::HashSet, sync::Arc};

    /// Clause 4.18 has the latest Scope before the window in force in it, whoever holds
    /// it. This broker's joins what a source answered of an entity, and ends an older one
    /// there. The entity the local read found has its own already, and one held nowhere
    /// here takes none.
    #[tokio::test]
    async fn the_scope_held_here_joins_an_entity_only_a_source_has_data_of() {
        let at = |raw: &str| raw.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        let vehicle = |number: u32| uri(&format!("urn:ngsi-ld:Vehicle:{number}"));
        let event = |path: &str, observed: &str| TemporalHistoryRow {
            attribute_name: expanded_properties::SCOPE.as_str().parse().expect("a valid attribute IRI"),
            attribute_type: AttributeType::Property,
            dataset_id: None,
            value: TemporalValue::Scopes(vec![path.parse().expect("a scope path")]),
            observed_at: Some(at(observed)),
            recorded_at: at(observed),
            created_at: Some(at(observed)),
            modified_at: Some(at(observed)),
            instance: EvolutionInstance::Scope,
            metadata: None,
            stream_extent: StreamExtent::Whole,
        };
        let broker = [1, 2, 3].into_iter().fold(StubBroker::new([]), |broker, number| {
            broker.holding_in_effect(vehicle(number), vec![event("/b", "2020-08-01T11:00:00Z")])
        });
        let part = |number: u32, scope: sonic_rs::Value| async move {
            let speed = json!([{"type": "Property", "value": 60, "observedAt": "2020-08-01T12:30:00Z"}]);
            let document = answered(&json!({"id": format!("urn:ngsi-ld:Vehicle:{number}"), "type": "Vehicle", "speed": speed, "scope": scope})).await;
            TemporalHistory::Instances(document)
        };
        let older = json!([{"type": "Property", "value": "/a", "observedAt": "2020-08-01T10:00:00Z"}]);
        let mut entities = [
            part(1, json!([])).await,
            part(2, older.clone()).await,
            part(3, json!([])).await,
            part(4, older).await,
        ];
        let params = admitted(TemporalQueryParameters {
            timerel: Some(TimeRel::After),
            time_at: Some(at("2020-08-01T12:00:00Z")),
            ..TemporalQueryParameters::default()
        });
        let context = ContextSpec::core_only();
        let reading = QueryReading {
            context: &context,
            language_targeting: LanguageTargeting::Specification,
        };
        service_over(Arc::new(broker), None)
            .join_scopes_held_here(&live_target(), &params, reading, &HashSet::from([vehicle(3)]), &mut entities)
            .await
            .expect("the Scopes read");
        let scopes = |document: &TemporalDocument| -> Vec<_> {
            let events = document.instances().filter(|(name, _)| name.is_scope());
            events.filter_map(|(_, event)| event.instant_on(TimeProp::Observed)).collect()
        };
        let held: Vec<Vec<_>> = entities.iter().filter_map(TemporalHistory::instances).map(scopes).collect();
        let (here, there) = (at("2020-08-01T11:00:00Z"), at("2020-08-01T10:00:00Z"));
        pretty_assertions::assert_eq!(held, [vec![here], vec![here], vec![], vec![there]]);
    }

    /// A window on `createdAt` or `modifiedAt` places the local part's
    /// instances by their system times, so the document keeps them, and a
    /// deletion keeps the instant it was deleted at.
    #[test]
    fn the_part_keeps_the_system_times_and_the_deletion_instant() {
        let at = |raw: &str| raw.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        let entity: Identifier = "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier");
        let speed = |value: TemporalValue, observed: Option<&str>, id: &str| TemporalHistoryRow {
            attribute_name: "https://example.com/speed".parse::<AttributeName>().expect("a valid attribute IRI"),
            attribute_type: AttributeType::Property,
            dataset_id: None,
            value,
            observed_at: observed.map(at),
            recorded_at: at("2020-08-01T11:00:00Z"),
            created_at: Some(at("2020-08-01T10:00:00Z")),
            modified_at: Some(at("2020-08-01T11:00:00Z")),
            instance: EvolutionInstance::Attribute(InstanceIdentity::Verbatim(id.parse().expect("a valid URI"))),
            metadata: None,
            stream_extent: StreamExtent::Whole,
        };
        let rows = vec![
            speed(
                TemporalValue::Number {
                    number: JsonNumber::try_from(60.0).expect("a finite number"),
                    datatype: None,
                },
                Some("2020-08-01T10:30:00Z"),
                "urn:ngsi-ld:Instance:1",
            ),
            speed(
                TemporalValue::Tombstone {
                    deleted_at: at("2020-08-01T11:30:00Z"),
                },
                None,
                "urn:ngsi-ld:Instance:2",
            ),
        ];
        let part = part_document(&entity, rows).expect("the rows read as instances");
        let instances = part.entity().attributes().get("https://example.com/speed").expect("speed").instances();
        pretty_assertions::assert_eq!(instances.len(), 2);
        let value = instances.first().expect("the value");
        pretty_assertions::assert_eq!(value.instant_on(TimeProp::Modified), Some(at("2020-08-01T11:00:00Z")));
        pretty_assertions::assert_eq!(value.instant_on(TimeProp::Created), Some(at("2020-08-01T10:00:00Z")));
        let deletion = instances.get(1).expect("the deletion");
        pretty_assertions::assert_eq!(deletion.instant_on(TimeProp::Deleted), Some(at("2020-08-01T11:30:00Z")));
        pretty_assertions::assert_eq!(part.id(), Some(&entity));
    }

    /// The split-query placement reads a deletion's own `observedAt`, so the
    /// part keeps it on a removed Scope; only the response drops it.
    #[test]
    fn the_part_keeps_the_observed_at_of_a_removed_scope() {
        let at = |raw: &str| raw.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        let entity: Identifier = "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier");
        let scope = expanded_properties::SCOPE.as_str();
        let row = TemporalHistoryRow {
            attribute_name: scope.parse::<AttributeName>().expect("a valid attribute IRI"),
            attribute_type: AttributeType::Property,
            dataset_id: None,
            value: TemporalValue::Tombstone {
                deleted_at: at("2020-08-01T11:30:00Z"),
            },
            observed_at: Some(at("2020-08-01T11:00:00Z")),
            recorded_at: at("2020-08-01T11:30:00Z"),
            created_at: Some(at("2020-08-01T10:00:00Z")),
            modified_at: Some(at("2020-08-01T11:30:00Z")),
            instance: EvolutionInstance::Attribute(InstanceIdentity::Verbatim("urn:ngsi-ld:Instance:1".parse().expect("a valid URI"))),
            metadata: None,
            stream_extent: StreamExtent::Whole,
        };
        let part = part_document(&entity, vec![row]).expect("the row reads as an instance");
        let removed = part.entity().attributes().get(scope).expect("scope").instances();
        pretty_assertions::assert_eq!(
            removed.first().expect("the removal").instant_on(TimeProp::Observed),
            Some(at("2020-08-01T11:00:00Z"))
        );
    }
}
