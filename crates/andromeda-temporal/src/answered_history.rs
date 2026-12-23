//! The instances a Context Source answered a temporal query with, read as the
//! history rows the store aggregates (clauses 4.5.19 and 5.7.4.4).
//!
//! An aggregated representation of an entity held in several parts aggregates
//! the instances of every part, so the instances a source answered with are
//! staged beside the local ones and aggregated by the same statement. Each
//! answered instance is read exactly as a written one is: it was expanded on
//! its own, so the instant it carries on every Temporal Property is the one it
//! carries, and read by [`ObservedInstance::read`], which decides its family,
//! dataset, value and metadata as the write path does. An instance whose value
//! is its family's deletion encoding observes nothing, so it records no row
//! and aggregates nothing.

use crate::{error::TemporalError, observed_instance::ObservedInstance};
use andromeda_ngsi_ld_entity::document::{EntityDocumentParts, attribute_member::AttributeMember, instance_document::InstanceDocument};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, instance_identity::InstanceIdentity, time::system_instant::SystemInstant};
use andromeda_ngsi_ld_model::temporal::{StreamExtent, TemporalHistoryRow, evolution_instance::EvolutionInstance, temporal_document::TemporalDocument};
use chrono::{DateTime, Utc};

/// The history one answered entity holds.
#[derive(Debug, Default)]
pub(crate) struct AnsweredHistory {
    /// One row per instance the answer observes.
    pub(crate) rows: Vec<TemporalHistoryRow>,
    /// Why the first instance left out for being none the model admits is
    /// none; `None` when every instance reads.
    pub(crate) refusal: Option<TemporalError>,
}

/// Read the temporal entity `answer` as the rows its instances record, each
/// stamped `recorded_at`.
///
/// The Scope history is the entity's own and observes no attribute, so it
/// records no row.
pub(crate) fn answered_history(answer: TemporalDocument, recorded_at: DateTime<Utc>) -> AnsweredHistory {
    let (entity, _times, _emptied) = answer.into_parts();
    let EntityDocumentParts { attributes, .. } = entity.into_parts();
    let mut history = AnsweredHistory::default();
    for (attribute_name, member) in attributes {
        let AttributeMember::Instances(instances) = member else {
            continue;
        };
        if attribute_name.is_scope() {
            continue;
        }
        for instance in instances {
            match instance_row(attribute_name.clone(), instance, recorded_at) {
                Ok(row) => history.rows.extend(row),
                Err(error) => history.refusal = history.refusal.or(Some(error)),
            }
        }
    }
    history
}

/// The row one answered instance records, or none when it observes nothing.
fn instance_row(attribute_name: AttributeName, document: InstanceDocument, recorded_at: DateTime<Utc>) -> Result<Option<TemporalHistoryRow>, TemporalError> {
    let created_at = document.created_at().map(SystemInstant::get);
    let modified_at = document.modified_at().map(SystemInstant::get);
    let Some(observed) = ObservedInstance::read(document)? else {
        return Ok(None);
    };
    let ObservedInstance {
        attribute_type,
        dataset_id,
        value,
        observed_at,
        instance_id,
        metadata,
    } = observed;
    Ok(Some(TemporalHistoryRow {
        attribute_name,
        attribute_type,
        dataset_id,
        value,
        observed_at,
        recorded_at,
        created_at,
        modified_at,
        instance: EvolutionInstance::Attribute(instance_id.map_or_else(InstanceIdentity::generate, InstanceIdentity::from_identifier)),
        metadata,
        stream_extent: StreamExtent::Whole,
    }))
}

#[cfg(test)]
mod tests {
    use crate::{answered_fixture::answered, answered_history::answered_history};
    use andromeda_ngsi_ld_lexicon::{attribute_type::AttributeType, time::date_time::NgsiLdDateTime};
    use andromeda_ngsi_ld_model::temporal::{StreamExtent, TemporalHistoryRow, TemporalValue, evolution_instance::EvolutionInstance};
    use andromeda_ngsi_ld_render::temporal::history_row::neutral_row_to_instance;
    use andromeda_ngsi_ld_vocabulary::expanded::properties;
    use chrono::{DateTime, Utc};
    use sonic_rs::{Value, json};

    fn at(raw: &str) -> DateTime<Utc> {
        raw.parse::<NgsiLdDateTime>().expect("a valid instant").get()
    }

    async fn rows_of(answer: &Value) -> Vec<TemporalHistoryRow> {
        let history = answered_history(answered(answer).await, at("2030-01-01T00:00:00Z"));
        assert!(history.refusal.is_none(), "{:?}", history.refusal);
        history.rows
    }

    /// Clause 4.8: every instance carries its own system times, and a window
    /// positioned on one reads each instance's own.
    #[tokio::test]
    async fn each_instance_keeps_its_own_axis() {
        let answer = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": [
                {"type": "Property", "value": 10, "modifiedAt": "2020-08-01T10:00:00Z", "instanceId": "urn:ngsi-ld:instance:1"},
                {"type": "Property", "value": 20, "modifiedAt": "2020-08-01T11:00:00Z", "instanceId": "urn:ngsi-ld:instance:2"}
            ]
        });
        let rows = rows_of(&answer).await;
        let axes: Vec<Option<DateTime<Utc>>> = rows.iter().map(|row| row.modified_at).collect();
        pretty_assertions::assert_eq!(axes, vec![Some(at("2020-08-01T10:00:00Z")), Some(at("2020-08-01T11:00:00Z"))]);
        pretty_assertions::assert_eq!(rows[0].attribute_name.as_str(), "https://example.com/speed");
    }

    /// Clause 4.5.0: an instance holding its family's deletion encoding ends an
    /// instance rather than observing one, so it aggregates nothing.
    #[tokio::test]
    async fn a_deletion_records_no_row() {
        let answer = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": [
                {"type": "Property", "value": 10, "observedAt": "2020-08-01T10:00:00Z"},
                {"type": "Property", "value": "urn:ngsi-ld:null", "observedAt": "2020-08-01T11:00:00Z"}
            ]
        });
        pretty_assertions::assert_eq!(rows_of(&answer).await.len(), 1);
    }

    /// The Scope history dates the entity, not an attribute, so it records no
    /// row.
    #[tokio::test]
    async fn the_scope_history_records_no_row() {
        let answer = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "scope": [{"type": "Property", "value": "/Madrid", "observedAt": "2020-08-01T10:00:00Z"}],
            "speed": [{"type": "Property", "value": 10, "observedAt": "2020-08-01T10:00:00Z"}]
        });
        pretty_assertions::assert_eq!(rows_of(&answer).await.len(), 1);
    }

    /// Clause 4.6.4 returns "the original content", so an instance this broker
    /// recorded reads back as the one a source answers without an `instanceId`,
    /// whatever its family holds, and the two are listed once.
    #[tokio::test]
    async fn an_instance_recorded_here_is_the_one_a_source_answers_without_an_id() {
        for instance in [
            json!({"type": "Property", "value": 10}),
            json!({"type": "Property", "value": 1.50, "unitCode": "CEL"}),
            json!({"type": "Property", "value": "gate", "source": {"type": "Property", "value": 3}}),
            json!({"type": "Property", "value": true}),
            json!({"type": "Property", "value": [1, "two", {"three": 3}]}),
            json!({"type": "Property", "value": "2020-08-01T10:00:00.500Z", "valueType": "DateTime"}),
            json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [4.5, 52.25]}}),
            json!({"type": "Relationship", "object": "urn:ngsi-ld:Driver:1"}),
            json!({"type": "Relationship", "object": ["urn:ngsi-ld:Driver:1", "urn:ngsi-ld:Driver:2"], "objectType": "Driver"}),
            json!({"type": "LanguageProperty", "languageMap": {"en": "yes", "fr": "oui"}}),
            json!({"type": "VocabProperty", "vocab": "Male"}),
            json!({"type": "JsonProperty", "json": {"id": 1, "of": [null]}}),
            json!({"type": "ListProperty", "valueList": ["1st", 2]}),
            json!({"type": "ListRelationship", "objectList": ["urn:ngsi-ld:Driver:1", "urn:ngsi-ld:Driver:2"]}),
        ] {
            let mut instance = instance;
            instance["observedAt"] = json!("2020-08-01T10:00:00Z");
            let document = answered(&json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": [instance]})).await;
            let row = answered_history(document.clone(), at("2030-01-01T00:00:00Z")).rows.pop().expect("one row");
            let recorded = neutral_row_to_instance(row).expect("the row reads back");
            let (_, from_a_source) = document.instances().next().expect("one instance");
            assert!(recorded.instance_id().is_some());
            assert!(recorded.is_restated_by(from_a_source), "{recorded:?} beside {from_a_source:?}");
        }
    }

    /// Clause 4.5.6 gives the Scope no `instanceId`, so what it holds tells its
    /// events apart wherever they were recorded.
    #[tokio::test]
    async fn a_scope_event_recorded_here_is_the_one_a_source_answers() {
        let event = |value: TemporalValue| TemporalHistoryRow {
            attribute_name: properties::SCOPE.as_str().parse().expect("the scope IRI"),
            attribute_type: AttributeType::Property,
            dataset_id: None,
            value,
            observed_at: Some(at("2020-08-01T10:00:00Z")),
            recorded_at: at("2030-01-01T00:00:00Z"),
            created_at: Some(at("2030-01-01T00:00:00Z")),
            modified_at: Some(at("2030-01-01T00:00:00Z")),
            instance: EvolutionInstance::Scope,
            metadata: None,
            stream_extent: StreamExtent::Whole,
        };
        for (paths, answer) in [(vec!["/a"], json!("/a")), (vec!["/a", "/b/c"], json!(["/a", "/b/c"]))] {
            let scopes = paths.iter().map(|path| path.parse().expect("a scope path")).collect();
            let recorded = neutral_row_to_instance(event(TemporalValue::Scopes(scopes))).expect("the row reads back");
            let scope = json!({"type": "Property", "value": answer, "observedAt": "2020-08-01T10:00:00Z", "modifiedAt": "2029-01-01T00:00:00Z"});
            let document = answered(&json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "scope": [scope]})).await;
            let (_, from_a_source) = document.instances().next().expect("one instance");
            assert!(recorded.is_restated_by(from_a_source), "{recorded:?} beside {from_a_source:?}");
        }
    }
}
