//! The keys and the nulls the JSON-LD processor drops from a written value are
//! the ones the clause 4.6.4 rule refuses, and what it keeps the rule admits,
//! except the `"@none"` language of a value object, which the processor keeps
//! and the rule refuses as no language tag.

use crate::expansion_fixture::engine;
use andromeda_json_literal::{JsonLiteral, raw_json::RawJson};
use andromeda_jsonld::{
    context_spec::ContextSpec,
    engine::{expanded_document_text::expanded_document_text, expansion_context::ExpansionContext},
};
use andromeda_ngsi_ld_model::attribute::{
    instance::AttributeValue,
    key_screening::{member_segment, screen_keys_in_member},
    member_reading::MemberReading,
};
use andromeda_ngsi_ld_representation::{
    compact_key_admission::{compact_key_error::CompactKeyError, screen_keys_in_nested_value},
    expansion_key_terms::ExpansionKeyTerms,
};
use jsonld::syntax::Keyword;
use sonic_rs::{JsonContainerTrait, Value, json};
use std::sync::Arc;

/// The expanded `hasValue` of the Property `p`.
const HAS_VALUE: &str = "https://uri.etsi.org/ngsi-ld/hasValue";

/// The expanded name of the Property `p`.
const P: &str = "https://uri.etsi.org/ngsi-ld/default-context/p";

/// The expanded name of the member `name` every probed value carries.
const NAME: &str = "https://uri.etsi.org/ngsi-ld/default-context/name";

/// What the JSON-LD processor expands `value` into, written as the value of
/// the Property `p` under the Core `@context` alone.
async fn expanded_value(value: &Value) -> Value {
    let context = engine().expansion_context(&ContextSpec::none()).await.expect("the core context processes");
    expanded_value_under(&context, value).await
}

/// The user `@context` `context` processed with the Core `@context`.
async fn processed(context: &Value) -> Arc<ExpansionContext> {
    let spec = ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("the context is JSON"));
    engine().expansion_context(&spec).await.expect("the context processes")
}

/// What the JSON-LD processor expands `value` into, written as the value of
/// the Property `p` under `context`.
async fn expanded_value_under(context: &ExpansionContext, value: &Value) -> Value {
    expansion_under(context, value).await.expect("the processor expands the document")
}

/// What the JSON-LD processor expands `value` into, written as the value of
/// the Property `p` under `context`; `None` when it refuses the document.
async fn expansion_under(context: &ExpansionContext, value: &Value) -> Option<Value> {
    let document = json!({"id": "urn:ngsi-ld:Probe:1", "type": "Probe", "p": {"type": "Property", "value": value}});
    let expanded = context.expand_text(&engine(), document.to_string().as_bytes()).await.ok()?;
    let expanded: Value = sonic_rs::from_str(&expanded_document_text(expanded)).expect("an expanded document is JSON");
    Some(expanded[0][P][0][HAS_VALUE].clone())
}

/// What the rule makes of `value`, written as a Property value.
fn screened(value: &Value) -> Result<(), CompactKeyError> {
    screened_under(value, ExpansionKeyTerms::core())
}

/// What the rule makes of `value`, written as a Property value, its keys read
/// through `terms`.
fn screened_under(value: &Value, terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    let text = RawJson::validated(value.to_string()).expect("the fixture is JSON");
    screen_keys_in_nested_value(text.piece(), terms)
}

/// A value a node object may hold under `keyword` without the processor
/// refusing the document.
fn probe_value(keyword: Keyword) -> Value {
    match keyword {
        Keyword::Base | Keyword::Vocab => json!("https://example.org/"),
        Keyword::Container => json!("@set"),
        Keyword::Direction => json!("ltr"),
        Keyword::Graph => json!([{"@id": "urn:ngsi-ld:C:1", "d": 1}]),
        Keyword::Id => json!("urn:ngsi-ld:A:1"),
        Keyword::Import => json!("https://example.org/context.jsonld"),
        Keyword::Included => json!([{"@id": "urn:ngsi-ld:E:1", "f": 1}]),
        Keyword::Index => json!("i"),
        Keyword::Json | Keyword::None => json!(1),
        Keyword::Language => json!("en"),
        Keyword::Nest => json!({"b": 1}),
        Keyword::Prefix | Keyword::Propagate | Keyword::Protected => json!(true),
        Keyword::Reverse => json!({"r": {"@id": "urn:ngsi-ld:B:1"}}),
        Keyword::Type => json!("T"),
        Keyword::Version => json!(1.1),
        Keyword::Context | Keyword::List | Keyword::Set | Keyword::Value => json!(null),
    }
}

/// Every keyword but `@context`, which the clause 5.5.7 rule reads, and
/// `@value`, `@list` and `@set`, which make the object no node object.
const NODE_KEYWORDS: [Keyword; 19] = [
    Keyword::Base,
    Keyword::Container,
    Keyword::Direction,
    Keyword::Graph,
    Keyword::Id,
    Keyword::Import,
    Keyword::Included,
    Keyword::Index,
    Keyword::Json,
    Keyword::Language,
    Keyword::Nest,
    Keyword::None,
    Keyword::Prefix,
    Keyword::Propagate,
    Keyword::Protected,
    Keyword::Reverse,
    Keyword::Type,
    Keyword::Version,
    Keyword::Vocab,
];

/// JSON-LD 1.1 section 9.2 and the Expansion Algorithm step 13.4: what the
/// processor keeps of a node object beside `name` is exactly what the rule
/// admits.
#[tokio::test]
async fn every_keyword_the_processor_drops_from_a_node_object_is_one_the_rule_refuses() {
    let mut dropped = Vec::new();
    for keyword in NODE_KEYWORDS {
        let value = json!({(keyword.into_str()): probe_value(keyword), "name": "y"});
        let expanded = expanded_value(&value).await;
        let kept = expanded[0]
            .as_object()
            .is_some_and(|node| node.iter().map(|(key, _)| key).any(|key| key != NAME));
        let refused = matches!(screened(&value), Err(CompactKeyError::DroppedKeyword { keyword: refused, .. }) if refused == keyword);
        pretty_assertions::assert_eq!(refused, !kept, "{keyword}: {expanded}");
        if refused {
            dropped.push(keyword);
        }
    }
    pretty_assertions::assert_eq!(dropped.len(), 12, "{dropped:?}");
}

/// JSON-LD 1.1 section 9.7: the processor reads a set object as its values
/// and keeps no `@index` of it.
#[tokio::test]
async fn the_index_beside_set_the_processor_drops_is_refused() {
    let value = json!({"@set": [1, 2], "@index": "i"});
    let expanded = expanded_value(&value).await;
    pretty_assertions::assert_eq!(expanded, json!([{"@value": 1}, {"@value": 2}]));
    assert!(matches!(screened(&value), Err(CompactKeyError::DroppedSetIndex { .. })));
}

/// JSON-LD 1.1 section 9.16: `@none` keys the core `languageMap`, and the
/// processor keeps the string under it.
#[tokio::test]
async fn the_none_key_of_a_core_language_map_survives_the_processor_and_the_rule() {
    let value = json!({"languageMap": {"@none": "x", "en": "y"}});
    let expanded = expanded_value(&value).await;
    let kept = expanded[0]["https://uri.etsi.org/ngsi-ld/hasLanguageMap"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|entry| entry["@value"] == json!("x"));
    assert!(kept, "{expanded}");
    assert!(screened(&value).is_ok());
}

/// Clauses 4.5.0 and 5.2.1: the processor removes a JSON `null` with the
/// entry or the item holding it and keeps the JSON null literal.
#[tokio::test]
async fn a_json_null_the_processor_drops_is_refused_and_the_null_literal_it_keeps_is_admitted() {
    let entry = json!({"a": null, "b": 1});
    pretty_assertions::assert_eq!(
        expanded_value(&entry).await,
        json!([{"https://uri.etsi.org/ngsi-ld/default-context/b": [{"@value": 1}]}])
    );
    assert!(matches!(screened(&entry), Err(CompactKeyError::NullValue { .. })));
    let item = json!(["a", null]);
    pretty_assertions::assert_eq!(expanded_value(&item).await, json!([{"@value": "a"}]));
    assert!(matches!(screened(&item), Err(CompactKeyError::NullValue { .. })));
    let literal = json!({"@type": "@json", "@value": null});
    pretty_assertions::assert_eq!(expanded_value(&literal).await, json!([{"@type": "@json", "@value": null}]));
    assert!(screened(&literal).is_ok());
}

/// JSON-LD 1.1 API, Expansion Algorithm step 13.3: the processor drops a key
/// whose term the context maps to null, defined as null or with a null `@id`,
/// with the value under it, and the rule refuses it.
#[tokio::test]
async fn a_key_its_context_maps_to_null_is_dropped_by_the_processor_and_refused_by_the_rule() {
    let value = json!({"dropped": 1, "name": "y"});
    for context in [json!({"dropped": null}), json!({"dropped": {"@id": null}})] {
        let context = processed(&context).await;
        pretty_assertions::assert_eq!(expanded_value_under(&context, &value).await, json!([{(NAME): [{"@value": "y"}]}]));
        assert!(
            matches!(screened_under(&value, context.terms().key_terms()), Err(CompactKeyError::NullMappedTerm { .. })),
            "{value}"
        );
    }
}

/// The expanded `hasLanguageMap` of a language map.
const HAS_LANGUAGE_MAP: &str = "https://uri.etsi.org/ngsi-ld/hasLanguageMap";

/// JSON-LD 1.1 API, Expansion Algorithm steps 13.7.4.2 and 13.8.3.7: the
/// processor keeps a map key only for the items of its value, and the rule
/// refuses an entry holding none.
#[tokio::test]
async fn a_map_entry_holding_no_value_is_dropped_by_the_processor_and_refused_by_the_rule() {
    for (value, kept) in [
        (
            json!({"languageMap": {"en": [], "fr": "x"}}),
            json!([{(HAS_LANGUAGE_MAP): [{"@language": "fr", "@value": "x"}]}]),
        ),
        (
            json!({"dataset": {"k": [[], {"@set": []}], "@none": {"name": "y"}}}),
            json!([{"https://uri.etsi.org/ngsi-ld/hasDataset": [{(NAME): [{"@value": "y"}]}]}]),
        ),
    ] {
        pretty_assertions::assert_eq!(expanded_value(&value).await, kept, "{value}");
        assert!(matches!(screened(&value), Err(CompactKeyError::EmptyMapEntry { .. })), "{value}");
    }
}

/// JSON-LD 1.1 API, Expansion Algorithm step 13.7.4.2: the processor drops
/// the tag of a `LanguageProperty` written with no string, and the rule over
/// the typed language map refuses it.
#[tokio::test]
async fn an_empty_entry_of_a_language_property_is_dropped_by_the_processor_and_refused_by_the_rule() {
    let label = json!({"type": "LanguageProperty", "languageMap": {"en": [], "fr": "x"}});
    let context = engine().expansion_context(&ContextSpec::none()).await.expect("the core context processes");
    let document = json!({"id": "urn:ngsi-ld:Probe:1", "type": "Probe", "label": label});
    let expanded = context
        .expand_text(&engine(), document.to_string().as_bytes())
        .await
        .expect("the processor expands the document");
    let expanded: Value = sonic_rs::from_str(&expanded_document_text(expanded)).expect("an expanded document is JSON");
    pretty_assertions::assert_eq!(
        expanded[0]["https://uri.etsi.org/ngsi-ld/default-context/label"][0][HAS_LANGUAGE_MAP],
        json!([{"@language": "fr", "@value": "x"}])
    );
    let text = RawJson::validated(label.to_string()).expect("the fixture is JSON");
    let member = <AttributeValue as MemberReading>::from_node("label", text.piece()).expect("the attribute decodes");
    assert!(matches!(
        screen_keys_in_member(&member, &[member_segment("label")], ExpansionKeyTerms::core()),
        Err(CompactKeyError::EmptyMapEntry { .. })
    ));
}

/// JSON-LD 1.1 API, Expansion Algorithm step 13.4.8 sets the expanded
/// `@language` of a value object to the string written, `"@none"` among them,
/// and the processor the broker runs keeps it, spelled or under an alias of
/// `@language`; step 15 refuses it beside a value that is no string. Outside a
/// language map `"@none"` names no language and is no language tag, so the
/// rule refuses it. A language tag the processor keeps, and the rule admits.
#[tokio::test]
async fn a_none_language_the_processor_keeps_on_a_value_object_is_refused_by_the_rule() {
    let core = engine().expansion_context(&ContextSpec::none()).await.expect("the core context processes");
    let aliasing = processed(&json!({"lingua": "@language"})).await;
    for (context, value, kept) in [
        (
            &core,
            json!({"@value": "x", "@language": "@none"}),
            Some(json!([{"@value": "x", "@language": "@none"}])),
        ),
        (&core, json!({"@value": 1, "@language": "@none"}), None),
        (
            &core,
            json!({"@value": "x", "@language": "@none", "@direction": "rtl"}),
            Some(json!([{"@value": "x", "@language": "@none", "@direction": "rtl"}])),
        ),
        (
            &aliasing,
            json!({"@value": "x", "lingua": "@none"}),
            Some(json!([{"@value": "x", "@language": "@none"}])),
        ),
    ] {
        pretty_assertions::assert_eq!(expansion_under(context, &value).await, kept, "{value}");
        assert!(
            matches!(screened_under(&value, context.terms().key_terms()), Err(CompactKeyError::NoneLanguage { .. })),
            "{value}"
        );
    }
    let tagged = json!({"@value": "x", "@language": "en"});
    pretty_assertions::assert_eq!(expanded_value(&tagged).await, json!([{"@value": "x", "@language": "en"}]));
    assert!(screened(&tagged).is_ok());
}

/// JSON-LD 1.1 API, Expansion Algorithm step 13.4.9: the processor keeps the
/// `@direction` of a value object as written or refuses the document, and
/// drops none, so the rule refuses no direction.
#[tokio::test]
async fn the_processor_keeps_or_refuses_every_direction_of_a_value_object() {
    let context = engine().expansion_context(&ContextSpec::none()).await.expect("the core context processes");
    for value in [
        json!({"@value": "x", "@direction": "ltr"}),
        json!({"@value": "x", "@direction": "rtl", "@language": "en"}),
        json!({"@value": "x", "@direction": "LTR"}),
        json!({"@value": "x", "@direction": "@none"}),
        json!({"@value": "x", "@direction": ""}),
        json!({"@value": 1, "@direction": "ltr"}),
        json!({"@value": {"a": 1}, "@type": "@json", "@direction": "ltr"}),
    ] {
        if let Some(expanded) = expansion_under(&context, &value).await {
            pretty_assertions::assert_eq!(expanded[0]["@direction"], value["@direction"], "{value}");
        }
        assert!(screened(&value).is_ok(), "{value}");
    }
}
