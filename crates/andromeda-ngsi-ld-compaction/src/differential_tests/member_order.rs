//! A compacted Entity holds its members in the order of their compacted
//! names, whatever order the stored state holds them in: its Attributes, the
//! sub-attributes of an instance, the members of a structured value and the
//! entries of a language map.

use crate::{
    differential_tests::{now, offline_engine},
    entity_compactor::{EntityCompactor, EntityRead},
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_entity::{
    attributes::Attributes,
    entity_state::EntityState,
    expanded_value::ExpandedValue,
    expanded_value_name::ExpandedValueName,
    family_value::FamilyValue,
    instance::Instance,
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;

/// The stored document of an Entity whose Attributes, sub-attributes, value
/// members and language entries are each out of name order, as bytes, so
/// that no serializer reorders them on the way in.
const STORED: &[u8] = br#"[{
    "@id": "urn:ngsi-ld:Vehicle:1",
    "@type": ["https://example.org/Vehicle"],
    "https://example.org/b": [{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 1}]}],
    "https://example.org/a": [{
        "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
        "https://uri.etsi.org/ngsi-ld/hasValue": [{
            "https://example.org/vz": [{"@value": 1}],
            "https://example.org/va": [{"@value": 2}]
        }],
        "https://example.org/sz": [{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 3}]}],
        "https://example.org/sa": [{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 4}]}]
    }],
    "https://example.org/c": [{
        "@type": ["https://uri.etsi.org/ngsi-ld/LanguageProperty"],
        "https://uri.etsi.org/ngsi-ld/hasLanguageMap": [
            {"@value": "z", "@language": "fr"},
            {"@value": "a", "@language": "en"}
        ]
    }]
}]"#;

/// The names of `attributes`, in the order the state holds them.
fn attribute_names(attributes: &Attributes) -> Vec<&str> {
    attributes.iter().map(|(name, _)| name.as_str()).collect()
}

/// The default instance of the Attribute `name` of `attributes`.
fn instance<'s>(attributes: &'s Attributes, name: &str) -> &'s Instance {
    attributes
        .get(name)
        .and_then(|instances| instances.get(None))
        .unwrap_or_else(|| panic!("{name} has a default instance"))
}

/// The member names of the structured value of `instance`, in the order the
/// state holds them.
fn value_member_names(instance: &Instance) -> Vec<&str> {
    let FamilyValue::Property { values, .. } = instance.value() else {
        panic!("the instance is a Property");
    };
    let [ExpandedValue::Node(node)] = values.as_slice() else {
        panic!("the Property holds one structured value");
    };
    node.members().keys().map(ExpandedValueName::as_str).collect()
}

/// Where each of `names` is written in `text`, in the order given.
fn positions(text: &str, names: &[&str]) -> Vec<usize> {
    names
        .iter()
        .map(|name| text.find(&format!("\"{name}\"")).unwrap_or_else(|| panic!("{name} is written in {text}")))
        .collect()
}

#[tokio::test]
async fn an_entity_reads_back_with_its_members_in_the_order_of_their_names() {
    let state = EntityState::from_slice(STORED).expect("the canonical codec reads the stored document");
    let attribute_a = instance(state.attributes(), "https://example.org/a");
    pretty_assertions::assert_eq!(
        attribute_names(state.attributes()),
        ["https://example.org/b", "https://example.org/a", "https://example.org/c"]
    );
    pretty_assertions::assert_eq!(
        attribute_names(attribute_a.sub_attributes()),
        ["https://example.org/sz", "https://example.org/sa"]
    );
    pretty_assertions::assert_eq!(value_member_names(attribute_a), ["https://example.org/vz", "https://example.org/va"]);

    let engine = offline_engine();
    let core = ContextSpec::core_only();
    let compactor = engine.compactor(&core);
    let read = EntityRead {
        id_override: None,
        sys_attrs: SysAttrsInclusion::Strip,
        now: now(),
    };
    let entity = EntityCompactor::new(&compactor).entity(&state, &read).await.expect("the entity compacts");
    let text = serde_json::to_string(&entity).expect("the entity renders");

    let ordered = |names: &[&str]| {
        let at = positions(&text, names);
        assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{names:?} in {text}");
    };
    ordered(&["https://example.org/a", "https://example.org/b", "https://example.org/c"]);
    ordered(&["https://example.org/sa", "https://example.org/sz"]);
    ordered(&["https://example.org/va", "https://example.org/vz"]);
    ordered(&["en", "fr"]);
}
