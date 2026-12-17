//! The names the walk writes (Attribute names, sub-attribute names, entity
//! type names) are checked against the name grammar once per request, and the
//! compact Entity read from the walk's tree takes the checked names. The
//! Entity, its body and every refusal are those of the processor route, which
//! reads every name from text.

use crate::{
    compacted::Compacted,
    differential_tests::{now, offline_engine, oracle, rendered, state_of},
    entity_compactor::{EntityCompactor, EntityRead},
    term_context::TermContext,
    walk::Walk,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::options::IdentifierCompaction};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use sonic_rs::{Object, Value, json};
use std::collections::BTreeSet;

/// The stored document of a Vehicle of `types` whose Property `attribute`
/// carries the sub-attribute `https://example.org/accuracy`.
fn stored_vehicle(types: &[&str], attribute: &str) -> Value {
    let mut entity = Object::new();
    entity.insert("@id", json!("urn:ngsi-ld:Vehicle:1"));
    entity.insert("@type", json!(types));
    entity.insert(
        attribute,
        json!([{
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 120}],
            "https://example.org/accuracy": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 0.5}]
            }]
        }]),
    );
    Value::from(vec![Value::from(entity)])
}

/// The keys of `node` the walk checked as attribute names, and how many type
/// names it holds checked.
fn checked(node: &Compacted<'_>, keys: &mut BTreeSet<String>) -> usize {
    match node {
        Compacted::TypeName(_) => 1,
        Compacted::Array(items) => items.iter().map(|item| checked(item, keys)).sum(),
        Compacted::Object(members) => members
            .iter()
            .map(|(key, member)| {
                if let Some(name) = key.name() {
                    keys.insert(name.to_string());
                }
                checked(member, keys)
            })
            .sum(),
        Compacted::Null | Compacted::Boolean(_) | Compacted::Number(_) | Compacted::String(_) | Compacted::Geometry(_) | Compacted::Uri(_) => 0,
    }
}

/// A user @context naming the Vehicle's terms, two of them outside the name
/// grammar.
fn user_context() -> ContextSpec {
    ContextSpec::from_body(
        JsonLiteral::admit(
            &json!({
                "speed": "https://example.org/speed",
                "accuracy": "https://example.org/accuracy",
                "Vehicle": "https://example.org/Vehicle",
                "Bio-region": "https://example.org/BioRegion",
                "max-speed": "https://example.org/maxSpeed"
            })
            .to_string(),
        )
        .expect("an admissible context"),
    )
}

/// One read of a stored Vehicle and what the walk checks in it.
struct NamesCase<'c> {
    /// What the case reads.
    name: &'static str,
    /// The @context the Vehicle is read under.
    context: &'c ContextSpec,
    /// The Vehicle's expanded types.
    types: &'static [&'static str],
    /// The expanded name of the Vehicle's Property.
    attribute: &'static str,
    /// The keys the walk checks as attribute names, among others.
    checked_keys: &'static [&'static str],
    /// How many type names the walk holds checked.
    type_names: usize,
    /// Whether both routes read the Vehicle or both refuse it.
    outcome: Outcome,
}

/// What both routes make of a case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// The compact Entity.
    Read,
    /// A refusal.
    Refused,
}

/// Clause 4.6.2: an Attribute name, a sub-attribute name and an entity type
/// name are terms, compact IRIs or absolute IRIs. A name the walk writes in
/// that grammar is checked once and carried to the compact Entity; a name
/// outside it (a term with a hyphen) is written as text and refused by the
/// model as the processor route refuses it. A second read by the same
/// compactor reads the remembered names alike.
#[tokio::test]
async fn the_names_the_walk_checked_reach_the_compact_entity_as_the_processor_route_reads_them() {
    let core = ContextSpec::core_only();
    let user = user_context();
    let cases = [
        NamesCase {
            name: "core-only",
            context: &core,
            types: &["https://example.org/Vehicle"],
            attribute: "https://example.org/speed",
            checked_keys: &["https://example.org/accuracy", "https://example.org/speed"],
            type_names: 1,
            outcome: Outcome::Read,
        },
        NamesCase {
            name: "core-only, two types",
            context: &core,
            types: &["https://example.org/Vehicle", "https://example.org/BioRegion"],
            attribute: "https://example.org/speed",
            checked_keys: &["https://example.org/accuracy", "https://example.org/speed"],
            type_names: 2,
            outcome: Outcome::Read,
        },
        NamesCase {
            name: "user",
            context: &user,
            types: &["https://example.org/Vehicle"],
            attribute: "https://example.org/speed",
            checked_keys: &["accuracy", "speed"],
            type_names: 1,
            outcome: Outcome::Read,
        },
        NamesCase {
            name: "user, a type outside the grammar",
            context: &user,
            types: &["https://example.org/Vehicle", "https://example.org/BioRegion"],
            attribute: "https://example.org/speed",
            checked_keys: &["accuracy", "speed"],
            type_names: 1,
            outcome: Outcome::Refused,
        },
        NamesCase {
            name: "user, an attribute outside the grammar",
            context: &user,
            types: &["https://example.org/Vehicle"],
            attribute: "https://example.org/maxSpeed",
            checked_keys: &["accuracy"],
            type_names: 1,
            outcome: Outcome::Refused,
        },
    ];
    let engine = offline_engine();
    for case in cases {
        let name = case.name;
        let compactor = engine.compactor(case.context);
        let stored = stored_vehicle(case.types, case.attribute);
        let state = state_of(&stored);
        let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
        let tree = Compacted::Object(
            Walk::new(&terms)
                .compact_state(&state, SysAttrsInclusion::Strip)
                .expect("the walk decides the entity"),
        );
        let mut checked_keys = BTreeSet::new();
        let checked_types = checked(&tree, &mut checked_keys);
        let read = EntityRead {
            id_override: None,
            sys_attrs: SysAttrsInclusion::Strip,
            now: now(),
        };
        let entities = EntityCompactor::new(&compactor);
        let first = rendered(entities.entity(&state, &read).await.map_err(|error| error.to_string()));
        let second = rendered(entities.entity(&state, &read).await.map_err(|error| error.to_string()));
        let expected = rendered(oracle::processor_entity(&compactor, &stored, None, SysAttrsInclusion::Strip, now()).await);
        let outcome = if first.is_ok() { Outcome::Read } else { Outcome::Refused };

        assert!(case.checked_keys.iter().all(|key| checked_keys.contains(*key)), "{name}: {checked_keys:?}");
        assert!(!checked_keys.contains("max-speed"), "{name}: {checked_keys:?}");
        pretty_assertions::assert_eq!(checked_types, case.type_names, "{name}");
        pretty_assertions::assert_eq!(outcome, case.outcome, "{name}: {first:?}");
        pretty_assertions::assert_eq!(first, expected, "{name}");
        pretty_assertions::assert_eq!(second, expected, "{name}");
    }
}
