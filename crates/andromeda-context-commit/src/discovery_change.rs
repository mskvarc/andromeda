//! Whether a write changes what discovery counts of an entity.
//!
//! Clause 5.7 discovery answers, per Entity type, how many Entities hold it and
//! which attributes they carry with the family of each, and per attribute how
//! many instances hold it. Every one of those counts is read off an Entity's
//! types and the name and family of each of its attribute instances
//! (clause 4.5.5), so a write that leaves both as the state it replaces held
//! them changes no count, whatever values it writes. Recording that here lets
//! a store that keeps those counts beside the current state leave them alone.

use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType};

/// Whether a write changes the types or the attribute instances of the entity
/// it replaces, as discovery counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryChange {
    /// The written state differs from the replaced state in a type, or in the
    /// name or family of an attribute instance, or in how many instances it
    /// holds, or lists the same ones in another order; and every write that
    /// replaces no read state (a creation, or a record built without the state
    /// it replaces) is one of these.
    Changed,
    /// The written state holds the types the replaced state held, and
    /// attribute instances of the same names and families, in the same order.
    Unchanged,
}

impl DiscoveryChange {
    /// What replacing `previous` with `current` does to the members discovery
    /// counts.
    ///
    /// The comparison walks both states in stored order, so a write that only
    /// reorders types or instances reads as changed: that costs the store a
    /// census change that nets out, never a count it misses.
    #[must_use]
    pub fn between(previous: &EntityState, current: &EntityState) -> DiscoveryChange {
        if previous.types() == current.types() && counted(previous).eq(counted(current)) {
            DiscoveryChange::Unchanged
        } else {
            DiscoveryChange::Changed
        }
    }
}

/// The name and family of every attribute instance of `state`, in stored
/// order.
fn counted(state: &EntityState) -> impl Iterator<Item = (&AttributeName, AttributeType)> {
    state.instance_families().map(|(name, _, family)| (name, family))
}

#[cfg(test)]
mod tests {
    use crate::discovery_change::DiscoveryChange;
    use andromeda_ngsi_ld_entity::{document::EntityDocument, entity_state::EntityState};
    use sonic_rs::{JsonValueMutTrait, Value, json};

    const VEHICLE: &str = "https://example.org/Vehicle";
    const SPEED: &str = "https://example.org/speed";
    const OWNER: &str = "https://example.org/owner";

    fn property(value: i64) -> Value {
        json!({"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": value}]})
    }

    fn relationship(object: &str) -> Value {
        json!({"@type": ["https://uri.etsi.org/ngsi-ld/Relationship"], "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": object}]})
    }

    /// `instance` given the `datasetId` `dataset`.
    fn in_dataset(mut instance: Value, dataset: &str) -> Value {
        if let Some(instance) = instance.as_object_mut() {
            instance.insert("https://uri.etsi.org/ngsi-ld/datasetId", json!([{"@id": dataset}]));
        }
        instance
    }

    /// The stored expanded document of an entity of `types` holding the given
    /// members, each an array of its instances.
    fn document(types: &[&str], members: &[(&str, Value)]) -> Vec<u8> {
        let mut node = json!({"@id": "urn:ngsi-ld:Vehicle:A", "@type": types});
        if let Some(node) = node.as_object_mut() {
            for (name, instances) in members {
                node.insert(name, instances.clone());
            }
        }
        sonic_rs::to_vec(&json!([node])).expect("JSON")
    }

    fn entity(types: &[&str], members: &[(&str, Value)]) -> EntityState {
        EntityState::from_slice(&document(types, members)).expect("a stored entity decodes")
    }

    /// Clause 5.6.2: updating the value of `speed` leaves every type and
    /// every instance's name and family as they were.
    #[test]
    fn a_value_update_leaves_what_discovery_counts_unchanged() {
        let previous = entity(
            &[VEHICLE],
            &[(SPEED, json!([property(1)])), (OWNER, json!([relationship("urn:ngsi-ld:Person:a")]))],
        );
        let mut current = EntityState::clone(&previous);
        let fragment = EntityDocument::from_slice(&document(&[VEHICLE], &[(SPEED, json!([property(2)]))])).expect("a written fragment decodes");
        current.update_attributes(&fragment).expect("speed is updated");
        pretty_assertions::assert_eq!(DiscoveryChange::between(&previous, &current), DiscoveryChange::Unchanged);
    }

    /// Discovery counts attribute instances (clause 5.7.2), so a second
    /// `datasetId` instance of a name the entity carries changes a count.
    #[test]
    fn an_added_dataset_instance_is_changed() {
        let previous = entity(&[VEHICLE], &[(SPEED, json!([property(1)]))]);
        let current = entity(&[VEHICLE], &[(SPEED, json!([property(1), in_dataset(property(2), "urn:ngsi-ld:Dataset:b")]))]);
        pretty_assertions::assert_eq!(DiscoveryChange::between(&previous, &current), DiscoveryChange::Changed);
    }

    /// Discovery lists the families of each attribute (clause 5.7.2), so an
    /// instance replaced by one of another family changes them.
    #[test]
    fn an_instance_of_another_family_is_changed() {
        let previous = entity(&[VEHICLE], &[(OWNER, json!([property(1)]))]);
        let current = entity(&[VEHICLE], &[(OWNER, json!([relationship("urn:ngsi-ld:Person:a")]))]);
        pretty_assertions::assert_eq!(DiscoveryChange::between(&previous, &current), DiscoveryChange::Changed);
    }

    #[test]
    fn a_removed_attribute_is_changed() {
        let previous = entity(
            &[VEHICLE],
            &[(SPEED, json!([property(1)])), (OWNER, json!([relationship("urn:ngsi-ld:Person:a")]))],
        );
        let current = entity(&[VEHICLE], &[(SPEED, json!([property(1)]))]);
        pretty_assertions::assert_eq!(DiscoveryChange::between(&previous, &current), DiscoveryChange::Changed);
    }

    #[test]
    fn an_added_type_is_changed() {
        let previous = entity(&[VEHICLE], &[(SPEED, json!([property(1)]))]);
        let current = entity(&[VEHICLE, "https://example.org/Car"], &[(SPEED, json!([property(1)]))]);
        pretty_assertions::assert_eq!(DiscoveryChange::between(&previous, &current), DiscoveryChange::Changed);
    }

    /// `scope` is a member clause 5.5.9 `attrs` reads, but it holds no
    /// attribute instance for discovery to count.
    #[test]
    fn an_added_scope_leaves_what_discovery_counts_unchanged() {
        let previous = entity(&[VEHICLE], &[(SPEED, json!([property(1)]))]);
        let current = entity(
            &[VEHICLE],
            &[
                (SPEED, json!([property(1)])),
                ("https://uri.etsi.org/ngsi-ld/scope", json!([{"@value": "/fleet/a"}])),
            ],
        );
        pretty_assertions::assert_eq!(DiscoveryChange::between(&previous, &current), DiscoveryChange::Unchanged);
    }
}
