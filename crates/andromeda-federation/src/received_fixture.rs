//! Entity versions in the model, and what the parts of a history are narrowed to,
//! for the merge tests.

use crate::temporal_result::SourceNarrowing;
use andromeda_ngsi_ld_entity::{attribute_instances::AttributeInstances, entity_state::EntityState};
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;
use andromeda_ngsi_ld_query::temporal::{emptied_entity::EmptiedEntity, window::TemporalWindow};
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Object, Value, json};

/// The default vocabulary every fixture attribute is named in.
const DEFAULT_VOCABULARY: &str = "https://uri.etsi.org/ngsi-ld/default-context/";

/// The expanded name of the attribute a fixture calls `term`.
pub(crate) fn iri(term: &str) -> String {
    format!("{DEFAULT_VOCABULARY}{term}")
}

/// A version of the entity `id` holding, for each `(term, instances)`, the
/// Property instances `instances` lists, each `{"value", "observedAt"?,
/// "datasetId"?}`.
pub(crate) fn version(id: &str, attributes: &[(&str, Value)]) -> ReceivedState {
    let mut stored = Object::new();
    stored.insert("@id", json!(id));
    stored.insert("@type", json!([iri("T")]));
    for (term, instances) in attributes {
        let written: Vec<Value> = instances
            .as_array()
            .into_iter()
            .flat_map(|instances| instances.iter())
            .map(|instance| {
                let mut node = Object::new();
                node.insert("@type", json!(["https://uri.etsi.org/ngsi-ld/Property"]));
                node.insert("https://uri.etsi.org/ngsi-ld/hasValue", json!([{"@value": instance["value"]}]));
                if let Some(observed) = instance.get("observedAt") {
                    node.insert(
                        "https://uri.etsi.org/ngsi-ld/observedAt",
                        json!([{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": observed}]),
                    );
                }
                if let Some(dataset) = instance.get("datasetId") {
                    node.insert("https://uri.etsi.org/ngsi-ld/datasetId", json!([{"@id": dataset}]));
                }
                Value::from(node)
            })
            .collect();
        stored.insert(&iri(term), Value::from(written));
    }
    let state = EntityState::from_slice(Value::from(vec![Value::from(stored)]).to_string().as_bytes()).expect("a stored state");
    ReceivedState {
        state,
        system_times: EntitySystemTimes::default(),
        linked: Vec::new(),
    }
}

/// How many instances the version holds of the attribute `term`.
pub(crate) fn instance_count(version: &ReceivedState, term: &str) -> usize {
    version.state.attributes().get(&iri(term)).map_or(0, AttributeInstances::len)
}

/// The narrowing of the parts of a history read over `window`, `emptied` saying
/// what an entity without data stands for.
pub(crate) const fn narrowed(window: TemporalWindow, emptied: EmptiedEntity) -> SourceNarrowing<'static> {
    SourceNarrowing {
        window,
        duration: None,
        emptied,
        held: None,
    }
}
