//! Expanded entities the tests over split linked entities store here and at context
//! sources, their names under `https://example.com/`.

use crate::query::hop_tenant_test_double::{Source, Sources, Store, Tenant, state};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::time::system_instant::SystemInstant;
use sonic_rs::{Value, json};

/// `q` with the names of the tests' Attributes written as the IRIs they are.
pub(crate) fn named(q: &str) -> String {
    ["room", "temperature", "humidity", "floor", "level", "wing", "far", "bare"]
        .iter()
        .fold(q.to_owned(), |q, name| q.replace(name, &format!("\"https://example.com/{name}\"")))
}

/// A Property of `value`.
pub(crate) fn property(value: i64) -> Value {
    json!({"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": value}]})
}

/// `instance` valid until `at`.
pub(crate) fn until(mut instance: Value, at: &str) -> Value {
    instance["https://uri.etsi.org/ngsi-ld/expiresAt"] = date_time(at);
    instance
}

/// `instance` observed at `at`.
pub(crate) fn observed(mut instance: Value, at: &str) -> Value {
    instance["https://uri.etsi.org/ngsi-ld/observedAt"] = date_time(at);
    instance
}

/// The part of the entity `id` of `entity_type` holding `attributes`.
pub(crate) fn part(id: &str, entity_type: &str, attributes: &[(&str, Value)]) -> EntityState {
    let mut document = json!({"@id": id, "@type": [format!("https://example.com/{entity_type}")]});
    for (name, instance) in attributes {
        document[format!("https://example.com/{name}").as_str()] = json!([instance.clone()]);
    }
    state(&json!([document]))
}

/// A Relationship to `id`, declared of `object_type`.
pub(crate) fn link(id: &str, object_type: &str) -> Value {
    json!({
        "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
        "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": id}],
        "https://uri.etsi.org/ngsi-ld/hasObjectType": [{"@id": format!("https://example.com/{object_type}")}]
    })
}

/// A Relationship to `id` that declares it of no type.
pub(crate) fn undeclared(id: &str) -> Value {
    json!({"@type": ["https://uri.etsi.org/ngsi-ld/Relationship"], "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": id}]})
}

/// `state`, every instance of it modified in `year`.
pub(crate) fn modified(mut state: EntityState, year: u16) -> EntityState {
    let at: SystemInstant = format!("{year}-01-01T00:00:00Z").parse().expect("an instant");
    state.stamp_attribute_instants(None, at);
    state
}

/// The value of a member that holds the instant `at`.
fn date_time(at: &str) -> Value {
    json!([{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": at}])
}

/// Sensor 1 names Room 1 as a Room and Room 2 as a Hall. Each is stored here and names
/// itself in its `wing`, Room 1 as a Hall and Room 2 as a Room.
pub(crate) fn two_that_change_types(sources: Vec<Source>) -> Tenant {
    let entities = vec![
        part("urn:s:1", "Sensor", &[("room", link("urn:r:1", "Room")), ("floor", link("urn:r:2", "Hall"))]),
        part("urn:r:1", "Room", &[("wing", link("urn:r:1", "Hall"))]),
        part("urn:r:2", "Hall", &[("wing", link("urn:r:2", "Room"))]),
    ];
    Tenant::of(Store { entities, ..Store::default() }, Sources::from(sources))
}
