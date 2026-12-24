//! Histories the capture tests put in the mouth of a source or of this broker.

use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument, slot::Slot};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, identifier::Identifier, time::date_time::NgsiLdDateTime};
use andromeda_ngsi_ld_model::{
    entity_system_times::EntitySystemTimes,
    registration::forwarding_mode::ForwardingMode,
    temporal::{
        StreamExtent,
        TemporalHistoryRow,
        TemporalValue,
        evolution_instance::EvolutionInstance,
        temporal_document::TemporalDocument,
        temporal_history::TemporalHistory,
    },
};
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use chrono::{DateTime, Datelike, Utc};
use indexmap::IndexMap;
use sonic_rs::{JsonContainerTrait, Value, json};

/// The identifier of vehicle `number`.
pub(super) fn identifier(number: u32) -> Identifier {
    format!("urn:ngsi-ld:Vehicle:{number}").parse().expect("a valid identifier")
}

/// The start of day `day` of January 2024.
pub(super) fn at(day: u32) -> DateTime<Utc> {
    stamp(day).get()
}

fn stamp(day: u32) -> NgsiLdDateTime {
    format!("2024-01-{day:02}T00:00:00Z").parse().expect("a valid instant")
}

/// An instance observed at the start of `day` when given.
fn instance(day: Option<u32>) -> InstanceDocument {
    InstanceDocument::builder()
        .family(Some(AttributeType::Property))
        .observed_at(day.map(|day| Slot::Set(stamp(day))))
        .build()
}

/// Vehicle `number` of the type `kind` with one `speed` instance on each of
/// `days`, and one Scope instance without an instant when `scoped`.
pub(super) fn vehicle(number: u32, kind: &str, days: &[u32], scoped: bool) -> TemporalDocument {
    let mut attributes = IndexMap::new();
    let mut put = |name: &str, instances: Vec<InstanceDocument>| {
        if !instances.is_empty() {
            let name: AttributeName = name.parse().expect("a valid attribute name");
            attributes.insert(name, AttributeMember::Instances(instances));
        }
    };
    put("https://example.com/speed", days.iter().map(|day| instance(Some(*day))).collect());
    put(properties::SCOPE.as_str(), scoped.then(|| instance(None)).into_iter().collect());
    let types = vec![format!("https://example.com/{kind}").parse().expect("a type")];
    let entity = EntityDocument::new(Some(identifier(number)), types, None, None, attributes);
    TemporalDocument::new(entity, EntitySystemTimes::default(), IndexMap::new())
}

/// The attribute the Scope events of a written vehicle are read as before they
/// are its Scope.
const WRITTEN_SCOPE: &str = "https://example.com/scope";

/// Vehicle `number` holding what `attributes` writes in the expanded form, its
/// Scope events as instances like every other.
pub(super) fn recorded(number: u32, attributes: &Value) -> TemporalDocument {
    let mut node = json!({"@id": identifier(number).as_str(), "@type": ["https://example.com/Vehicle"]});
    for (name, instances) in attributes.as_object().expect("the attributes by name") {
        let name = if name == properties::SCOPE.as_str() { WRITTEN_SCOPE } else { name };
        node[name] = instances.clone();
    }
    let mut entity = EntityDocument::from_slice(json!([node]).to_string().as_bytes()).expect("a written document");
    if let Some(events) = entity.attributes_mut().shift_remove(WRITTEN_SCOPE) {
        let scope: AttributeName = properties::SCOPE.as_str().parse().expect("a valid attribute name");
        entity.attributes_mut().insert(scope, events);
    }
    TemporalDocument::new(entity, EntitySystemTimes::default(), IndexMap::new())
}

/// The Scope `path` this broker recorded on `day`.
pub(super) fn scope_row(path: &str, day: u32) -> TemporalHistoryRow {
    TemporalHistoryRow {
        attribute_name: properties::SCOPE.as_str().parse().expect("a valid attribute name"),
        attribute_type: AttributeType::Property,
        dataset_id: None,
        value: TemporalValue::Scopes(vec![path.parse().expect("a scope path")]),
        observed_at: Some(at(day)),
        recorded_at: at(day),
        created_at: Some(at(day)),
        modified_at: Some(at(day)),
        instance: EvolutionInstance::Scope,
        metadata: None,
        stream_extent: StreamExtent::Whole,
    }
}

/// The days `document` holds a `speed` instance of, and how many Scope
/// instances it holds.
pub(super) fn held(document: &TemporalDocument) -> (Vec<u32>, usize) {
    let days: Vec<u32> = document
        .instances()
        .filter_map(|(_, instance)| instance.observed_at()?.as_set().map(|observed| observed.get().day()))
        .collect();
    let scopes = document.instance_count() - days.len();
    (days, scopes)
}

/// What an inclusive source answers with `entities`.
pub(super) fn answer(entities: Vec<TemporalDocument>) -> ForwardedTemporalEntities {
    ForwardedTemporalEntities {
        registration_id: Some("urn:ngsi-ld:ContextSourceRegistration:1".parse().expect("a valid identifier")),
        mode: ForwardingMode::Inclusive,
        entities: entities.into_iter().map(TemporalHistory::Instances).collect(),
        warnings: Vec::new(),
        linked_map: None,
        partial_pages: Vec::new(),
    }
}
