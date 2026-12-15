use crate::claim_standing::{StoredFootprint, standing};
use andromeda_context_commit::{
    atomic_write::AtomicWrite,
    entity_mutation::EntityMutation,
    entity_record::EntityRecord,
    history_record::HistoryRecord,
    registration_fence::FenceStanding,
};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use pretty_assertions::assert_eq;
use sonic_rs::json;
use std::{fmt::Write, sync::Arc};

const VEHICLE: &str = "https://example.org/Vehicle";
const SPEED: &str = "https://example.org/speed";
const COLOUR: &str = "https://example.org/colour";
const PROPERTY: &str = "https://uri.etsi.org/ngsi-ld/Property";
const HAS_VALUE: &str = "https://uri.etsi.org/ngsi-ld/hasValue";

fn identifier(id: &str) -> Arc<Identifier> {
    Arc::new(id.parse().expect("a valid identifier"))
}

/// The expanded Vehicle `id` holding each of `values`, an Attribute name and
/// its Property value.
fn vehicle(id: &str, values: &[(&str, i64)]) -> Arc<EntityState> {
    let attributes = values.iter().fold(String::new(), |mut text, (name, value)| {
        write!(text, r#","{name}":[{{"@type":["{PROPERTY}"],"{HAS_VALUE}":[{{"@value":{value}}}]}}]"#).expect("a String takes every write");
        text
    });
    let document = format!(r#"[{{"@id":"{id}","@type":["{VEHICLE}"]{attributes}}}]"#);
    Arc::new(EntityState::from_slice(document.as_bytes()).expect("an expanded entity decodes"))
}

fn creation(id: &str, state: Arc<EntityState>) -> AtomicWrite {
    AtomicWrite::builder()
        .entity_id(identifier(id))
        .entity(EntityMutation::Insert(EntityRecord::from_state(state).expect("a projection")))
        .build()
}

fn update(id: &str, previous: &Arc<EntityState>, state: Arc<EntityState>) -> AtomicWrite {
    AtomicWrite::builder()
        .entity_id(identifier(id))
        .entity(EntityMutation::Update(EntityRecord::replacing(previous, state).expect("a projection")))
        .build()
}

/// A registration in `mode` of `information`.
fn registration(mode: &str, information: &sonic_rs::Value) -> ContextSourceRegistration {
    sonic_rs::from_value(&json!({
        "id": "urn:ngsi-ld:ContextSourceRegistration:claim",
        "type": "ContextSourceRegistration",
        "endpoint": "https://source.example.org",
        "mode": mode,
        "information": information,
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("a valid registration")
}

/// An exclusive registration of `attribute` on the Vehicle `id`.
fn exclusive(id: &str, attribute: &str) -> ContextSourceRegistration {
    registration("exclusive", &json!([{"entities": [{"id": id, "type": VEHICLE}], "propertyNames": [attribute]}]))
}

fn standing_of(registrations: &[ContextSourceRegistration], writes: &[AtomicWrite]) -> FenceStanding {
    let footprints: Vec<StoredFootprint<'_>> = writes.iter().filter_map(StoredFootprint::of).collect();
    standing(registrations, &footprints)
}

/// Clause 5.9.2.4: an exclusive registration claims its Attributes of the
/// Entity it names, so a write giving the Entity one of them stores what it
/// claims.
#[test]
fn an_exclusive_registration_claims_an_attribute_a_write_gives_its_entity() {
    let before = vehicle("urn:ngsi-ld:Vehicle:a", &[]);
    let write = update("urn:ngsi-ld:Vehicle:a", &before, vehicle("urn:ngsi-ld:Vehicle:a", &[(SPEED, 80)]));
    assert_eq!(standing_of(&[exclusive("urn:ngsi-ld:Vehicle:a", SPEED)], &[write]), FenceStanding::Overtaken);
}

#[test]
fn an_exclusive_registration_of_another_attribute_or_another_entity_claims_nothing() {
    let before = vehicle("urn:ngsi-ld:Vehicle:a", &[]);
    let write = update("urn:ngsi-ld:Vehicle:a", &before, vehicle("urn:ngsi-ld:Vehicle:a", &[(SPEED, 80)]));
    let registrations = [exclusive("urn:ngsi-ld:Vehicle:a", COLOUR), exclusive("urn:ngsi-ld:Vehicle:b", SPEED)];
    assert_eq!(standing_of(&registrations, &[write]), FenceStanding::Stands);
}

/// Clause 4.3.6.2: an inclusive or auxiliary registration leaves the broker
/// holding what it registers.
#[test]
fn an_inclusive_or_auxiliary_registration_claims_nothing() {
    let information = json!([{"entities": [{"id": "urn:ngsi-ld:Vehicle:a", "type": VEHICLE}], "propertyNames": [SPEED]}]);
    let write = creation("urn:ngsi-ld:Vehicle:a", vehicle("urn:ngsi-ld:Vehicle:a", &[(SPEED, 80)]));
    let registrations = [registration("inclusive", &information), registration("auxiliary", &information)];
    assert_eq!(standing_of(&registrations, &[write]), FenceStanding::Stands);
}

/// Clause 5.9.2.4: a redirect registration claims the Entities it matches, so
/// creating one stores what it claims whatever the Entity holds.
#[test]
fn a_redirect_registration_claims_an_entity_created_of_its_type_holding_nothing() {
    let write = creation("urn:ngsi-ld:Vehicle:a", vehicle("urn:ngsi-ld:Vehicle:a", &[]));
    let redirect = registration("redirect", &json!([{"entities": [{"type": VEHICLE}]}]));
    assert_eq!(standing_of(&[redirect], &[write]), FenceStanding::Overtaken);
}

/// A write that restates what the Entity holds changes nothing a registration
/// could claim.
#[test]
fn a_write_changing_nothing_stores_nothing_a_registration_claims() {
    let before = vehicle("urn:ngsi-ld:Vehicle:a", &[(SPEED, 80)]);
    let write = update("urn:ngsi-ld:Vehicle:a", &before, vehicle("urn:ngsi-ld:Vehicle:a", &[(SPEED, 80)]));
    let registrations = [
        exclusive("urn:ngsi-ld:Vehicle:a", SPEED),
        registration("redirect", &json!([{"entities": [{"type": VEHICLE}]}])),
    ];
    assert_eq!(standing_of(&registrations, &[write]), FenceStanding::Stands);
}

/// Only the Attributes the write adds or changes count: one the Entity held
/// unchanged was held before the registration claimed it.
#[test]
fn only_the_attributes_a_write_changes_are_claimed() {
    let before = vehicle("urn:ngsi-ld:Vehicle:a", &[(SPEED, 80), (COLOUR, 1)]);
    let recoloured = update("urn:ngsi-ld:Vehicle:a", &before, vehicle("urn:ngsi-ld:Vehicle:a", &[(SPEED, 80), (COLOUR, 2)]));
    let faster = update("urn:ngsi-ld:Vehicle:a", &before, vehicle("urn:ngsi-ld:Vehicle:a", &[(SPEED, 90), (COLOUR, 1)]));
    let claim = [exclusive("urn:ngsi-ld:Vehicle:a", SPEED)];
    assert_eq!(standing_of(&claim, &[recoloured]), FenceStanding::Stands);
    assert_eq!(standing_of(&claim, &[faster]), FenceStanding::Overtaken);
}

/// A deletion stores nothing; a write recording instances it folds into no
/// current state names no Attribute apart, so a registration covering its
/// Entity claims it.
#[test]
fn a_deletion_is_never_claimed_and_a_recorded_evolution_is_claimed_by_any_registration_covering_its_entity() {
    let deletion = AtomicWrite::builder()
        .entity_id(identifier("urn:ngsi-ld:Vehicle:a"))
        .entity(EntityMutation::Delete)
        .build();
    let recorded = AtomicWrite::builder()
        .entity_id(identifier("urn:ngsi-ld:Vehicle:a"))
        .entity(EntityMutation::None)
        .history(vec![HistoryRecord::Observations(vehicle("urn:ngsi-ld:Vehicle:a", &[(COLOUR, 1)]))])
        .build();
    let claim = [exclusive("urn:ngsi-ld:Vehicle:a", SPEED)];
    assert_eq!(standing_of(&claim, &[deletion]), FenceStanding::Stands);
    assert_eq!(standing_of(&claim, &[recorded]), FenceStanding::Overtaken);
}

/// A commit of several writes is held back by a claim on any one of them.
#[test]
fn a_claim_on_one_write_of_a_commit_holds_the_whole_commit_back() {
    let claimed = creation("urn:ngsi-ld:Vehicle:a", vehicle("urn:ngsi-ld:Vehicle:a", &[(SPEED, 80)]));
    let free = creation("urn:ngsi-ld:Vehicle:b", vehicle("urn:ngsi-ld:Vehicle:b", &[(SPEED, 80)]));
    assert_eq!(
        standing_of(&[exclusive("urn:ngsi-ld:Vehicle:a", SPEED)], &[free, claimed]),
        FenceStanding::Overtaken
    );
}
