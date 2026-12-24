//! A term the core @context defines for an attribute's own members never names
//! an attribute (clause 4.5.1), whichever expansion path reads the write.

use crate::{
    expansion_fixture::{attribute, engine, entity, patch, temporal},
    normalization::Normalization,
};
use sonic_rs::{Value, json};

/// The refusal both expansions give a write naming an attribute `value`,
/// which the protected core @context expands to `ngsi-ld:hasValue` (clause
/// 5.5.7).
const VALUE_REFUSAL: &str =
    "'value' (https://uri.etsi.org/ngsi-ld/hasValue) is a member the NGSI-LD core @context defines for itself and cannot be used as an attribute name";

#[tokio::test]
async fn an_entity_attribute_named_value_is_refused_on_both_paths() {
    let refusal = entity(
        &engine(),
        json!({"id": "urn:ngsi-ld:Vehicle:r", "type": "Vehicle", "value": {"type": "Property", "value": 1}}),
        Normalization::Entity,
    )
    .await
    .expect("the fixture expands")
    .refused();
    pretty_assertions::assert_eq!(refusal, VALUE_REFUSAL);
}

#[tokio::test]
async fn an_append_fragment_attribute_named_value_is_refused_on_both_paths() {
    let refusal = patch(&engine(), json!({"value": {"type": "Property", "value": 1}}), Normalization::Entity)
        .await
        .expect("the fixture expands")
        .refused();
    pretty_assertions::assert_eq!(refusal, VALUE_REFUSAL);
}

#[tokio::test]
async fn a_merge_patch_attribute_named_dataset_id_is_refused_on_both_paths() {
    let refusal = patch(
        &engine(),
        json!({"datasetId": {"type": "Property", "value": 1}}),
        Normalization::MemberDeletions,
    )
    .await
    .expect("the fixture expands")
    .refused();
    pretty_assertions::assert_eq!(
        refusal,
        "'datasetId' (https://uri.etsi.org/ngsi-ld/datasetId) is a member the NGSI-LD core @context defines for itself and cannot be used as an attribute name"
    );
}

#[tokio::test]
async fn a_client_term_beside_the_reserved_ones_still_names_an_attribute() {
    let document = entity(
        &engine(),
        json!({"id": "urn:ngsi-ld:Vehicle:r", "type": "Vehicle", "reading": {"type": "Property", "value": 1}}),
        Normalization::Entity,
    )
    .await
    .expect("the fixture expands")
    .agreed();
    assert!(document.attributes().contains_key("https://uri.etsi.org/ngsi-ld/default-context/reading"));
}

/// Clause 5.2.5 has an attribute's own `previousValue` ignored. One written on
/// the entity is no member of an attribute but the name of one, which is refused
/// as every reserved name is rather than left out unsaid.
#[tokio::test]
async fn an_entity_attribute_named_previous_value_is_refused_on_both_paths() {
    let refusal = entity(
        &engine(),
        json!({"id": "urn:ngsi-ld:Vehicle:r", "type": "Vehicle", "previousValue": {"type": "Property", "value": 1}}),
        Normalization::Entity,
    )
    .await
    .expect("the fixture expands")
    .refused();
    pretty_assertions::assert_eq!(
        refusal,
        "'previousValue' (https://uri.etsi.org/ngsi-ld/hasPreviousValue) is a member the NGSI-LD core @context defines for itself and cannot be used as an attribute name"
    );
}

/// Clause 4.15 has an answer add `lang` to the Property it converts a
/// `LanguageProperty` to, "an additional non-reified subproperty". A client that
/// writes the answer back writes the Property alone, at every depth and by the
/// IRI of the term as by the term.
#[tokio::test]
async fn the_lang_of_an_answer_is_no_sub_attribute_on_either_path() {
    let engine = engine();
    let written = |label: Value| json!({"id": "urn:ngsi-ld:Sign:1", "type": "Sign", "label": label});
    let plain = json!({"type": "Property", "value": "noord", "source": {"type": "Property", "value": 1}});
    let expected = entity(&engine, written(plain), Normalization::Entity)
        .await
        .expect("the fixture expands")
        .agreed();
    for (name, lang) in [
        ("lang", json!("nl")),
        ("lang", json!({"type": "Property", "value": "nl"})),
        ("https://uri.etsi.org/ngsi-ld/lang", json!("nl")),
    ] {
        let mut source = json!({"type": "Property", "value": 1});
        source[name] = lang.clone();
        let mut label = json!({"type": "Property", "value": "noord", "source": source});
        label[name] = lang.clone();
        let document = entity(&engine, written(label), Normalization::Entity)
            .await
            .expect("the fixture expands")
            .agreed();
        pretty_assertions::assert_eq!(document, expected, "{name}: {lang}");
    }
}

/// The same holds for a Temporal Evolution and for a bare Attribute Fragment.
#[tokio::test]
async fn the_lang_of_an_answer_is_dropped_from_an_evolution_and_from_a_fragment() {
    let engine = engine();
    let evolution = |instance: Value| json!({"id": "urn:ngsi-ld:Sign:1", "type": "Sign", "label": [instance]});
    let dated = |lang: Option<&str>| {
        let mut instance = json!({"type": "Property", "value": "noord", "observedAt": "2026-01-01T00:00:00Z"});
        if let Some(lang) = lang {
            instance["lang"] = json!(lang);
        }
        instance
    };
    let with = temporal(&engine, evolution(dated(Some("nl")))).await.expect("the fixture expands").agreed();
    let without = temporal(&engine, evolution(dated(None))).await.expect("the fixture expands").agreed();
    pretty_assertions::assert_eq!(with, without);
    let with = attribute(&engine, "label", dated(Some("nl"))).await.expect("the fixture expands").agreed();
    let without = attribute(&engine, "label", dated(None)).await.expect("the fixture expands").agreed();
    pretty_assertions::assert_eq!(with, without);
}
