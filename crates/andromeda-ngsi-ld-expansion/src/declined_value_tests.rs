//! A write the typed walk declines is counted against the entity value limit
//! before the JSON-LD processor expands it (clause 6.3.2). A body context that
//! gives an attribute term a property-scoped context which does not propagate
//! makes the walk decline the attribute before it counts any of its members, so
//! only the count taken from the typed model stands between the processor and
//! the whole write. An alias of `@nest` makes the walk decline the one
//! attribute written with it, and the other attributes count as the walk
//! counts them, under the context.

use crate::{
    decline::Decline,
    entity_expansion::EntityExpansion,
    error::ExpansionError,
    expansion_fixture::{admitted, engine},
    model_census::ModelCensus,
    normalization::Normalization,
    typed_expander::TypedExpander,
    typed_expansion::TypedExpansion,
};
use andromeda_json_literal::raw_json::RawJson;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::{
    attribute::{member_reading::MemberReading, merge_member::MergeMember},
    entity::{Entity, EntityPatch},
    request_body::RequestBody,
};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_representation::{compact_node::produced_node::ProducedNode, payload_budget::PayloadBudgetExceeded};
use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Object, Value, json};
use std::{fmt::Debug, num::NonZeroUsize};

/// A limit of `values` values.
pub(crate) fn limit(values: usize) -> JsonValueLimit {
    JsonValueLimit::new(NonZeroUsize::new(values).expect("a positive limit"))
}

/// A body context defining each of `terms` as a term whose scoped context does
/// not propagate, which the walk declines wherever the term is written.
fn declining_context(terms: &[&str]) -> Value {
    let mut definitions = Object::new();
    for term in terms {
        let iri = if term.contains("://") {
            (*term).to_owned()
        } else {
            format!("https://example.org/declined/{term}")
        };
        definitions.insert(term, json!({"@id": iri, "@context": {"@propagate": false}}));
    }
    Value::from(vec![Value::from(definitions)])
}

/// An entity carrying `members` beside its identifier and type, under a
/// context declining each member's term.
fn entity(members: &Value) -> Value {
    let members = members.as_object().expect("members");
    let terms: Vec<&str> = members.iter().map(|(key, _)| key).collect();
    let mut body = json!({"id": "urn:ngsi-ld:Car:1", "type": "Car", "@context": declining_context(&terms)});
    body.as_object_mut().expect("an object").extend(members);
    body
}

/// The values the attribute `nested` of [`nesting_entity`] counts from its
/// written form: its value object, the object under the alias and the number.
const NESTED_VALUES: usize = 3;

/// The numbers `0..count`.
pub(crate) fn numbers(count: u32) -> Vec<u32> {
    (0..count).collect()
}

/// An entity carrying `members` under a body context aliasing `@nest` beside
/// `definitions`, with an attribute `nested` nesting a member under the alias:
/// the walk declines the request at that attribute and reads every other.
fn nesting_entity(definitions: &Value, members: &Value) -> Value {
    let mut context = json!({"nesting": "@nest"});
    context
        .as_object_mut()
        .expect("an object")
        .extend(definitions.as_object().expect("definitions"));
    let mut body = json!({
        "id": "urn:ngsi-ld:Car:1",
        "type": "Car",
        "@context": [context],
        "nested": {"type": "Property", "value": {"nesting": {"level": 1}}}
    });
    body.as_object_mut().expect("an object").extend(members.as_object().expect("members"));
    body
}

/// Assert a clause 6.3.2 refusal naming the limit of `values` values.
pub(crate) fn assert_refused<T: Debug>(expanded: Result<T, ExpansionError>, values: usize) {
    match expanded {
        Err(ExpansionError::PayloadBudget(PayloadBudgetExceeded::EntityJsonValues { limit: refused })) => pretty_assertions::assert_eq!(refused, limit(values)),
        other => panic!("expected the value limit of {values} to refuse the write, got {other:?}"),
    }
}

/// Expand the entity `body` bounded by `values` values, or by none.
async fn expand_entity(body: Value, values: Option<usize>) -> Result<(), ExpansionError> {
    let (body, spec) = admitted(body);
    let engine = engine();
    let context = engine.expansion_context(&spec).await.expect("the declining context processes");
    let entity: Entity = sonic_rs::from_value(&body).expect("a typed entity");
    let expansion = EntityExpansion::from_context(&engine, context);
    let expansion = values.map_or(expansion.clone(), |values| expansion.bounded_by(limit(values)));
    expansion.entity(&entity, Normalization::Entity).await.map(|_document| ())
}

/// Expand the entity `body` read as the transport reads it, its member names
/// read through the terms of its context, bounded by `values` values.
async fn expand_read_entity(body: Value, values: usize) -> Result<(), ExpansionError> {
    let (body, spec) = admitted(body);
    let engine = engine();
    let context = engine.expansion_context(&spec).await.expect("the context processes");
    let entity = <Entity>::from_request_text(body.to_string().as_bytes(), context.terms().reading()).expect("the entity reads");
    EntityExpansion::from_context(&engine, context)
        .bounded_by(limit(values))
        .entity(&entity, Normalization::Entity)
        .await
        .map(|_document| ())
}

/// Assert that `body` is admitted at `values` values and refused at one fewer.
async fn assert_counts(body: &Value, values: usize) {
    expand_entity(body.clone(), Some(values)).await.expect("the write is within the limit");
    assert_refused(expand_entity(body.clone(), Some(values - 1)).await, values - 1);
}

#[tokio::test]
async fn the_walk_declines_an_attribute_whose_scoped_context_does_not_propagate() {
    let (body, spec) = admitted(entity(&json!({"speed": {"type": "Property", "value": 1}})));
    let context = engine().expansion_context(&spec).await.expect("the context processes");
    let entity: Entity = sonic_rs::from_value(&body).expect("a typed entity");
    let walked = TypedExpander::new(&context)
        .bounded_by(limit(1))
        .entity(&entity, Normalization::Entity)
        .expect("a declined walk");
    pretty_assertions::assert_eq!(walked, TypedExpansion::Declined(Decline::NonPropagatedContext));
}

#[tokio::test]
async fn a_declined_property_value_counts_each_of_its_items() {
    let numbers: Vec<u32> = (0..20).collect();
    assert_counts(&entity(&json!({"speed": {"type": "Property", "value": numbers}})), 20).await;
}

#[tokio::test]
async fn a_declined_value_counts_the_terms_of_a_structured_value() {
    assert_counts(&entity(&json!({"speed": {"type": "Property", "value": {"a": [1, 2, 3], "b": "x"}}})), 5).await;
}

#[tokio::test]
async fn a_declined_value_list_counts_its_items() {
    assert_counts(&entity(&json!({"speeds": {"type": "ListProperty", "valueList": [1, 2, 3]}})), 3).await;
}

#[tokio::test]
async fn a_declined_relationship_counts_each_target() {
    assert_counts(
        &entity(&json!({"owner": {"type": "Relationship", "object": ["urn:ngsi-ld:A:1", "urn:ngsi-ld:A:2", "urn:ngsi-ld:A:3"]}})),
        3,
    )
    .await;
}

#[tokio::test]
async fn a_declined_list_relationship_counts_the_list_and_each_entry() {
    assert_counts(
        &entity(&json!({"friends": {"type": "ListRelationship", "objectList": ["urn:ngsi-ld:A:1", "urn:ngsi-ld:A:2"]}})),
        3,
    )
    .await;
}

#[tokio::test]
async fn a_declined_vocab_property_counts_each_term() {
    assert_counts(&entity(&json!({"kind": {"type": "VocabProperty", "vocab": ["a", "b", "c"]}})), 3).await;
}

#[tokio::test]
async fn a_declined_language_property_counts_the_map_and_each_string() {
    assert_counts(
        &entity(&json!({"name": {"type": "LanguageProperty", "languageMap": {"en": ["a", "b"], "fr": "c"}}})),
        4,
    )
    .await;
}

#[tokio::test]
async fn the_values_of_a_declined_sub_attribute_count_with_the_rest() {
    let body =
        entity(&json!({"speed": {"type": "Property", "value": 1, "source": {"type": "Relationship", "object": ["urn:ngsi-ld:A:1", "urn:ngsi-ld:A:2"]}}}));
    assert_counts(&body, 3).await;
}

#[tokio::test]
async fn the_attributes_of_a_declined_entity_count_together() {
    let body = entity(&json!({
        "speed": {"type": "Property", "value": [1, 2]},
        "owner": {"type": "Relationship", "object": "urn:ngsi-ld:A:1"}
    }));
    assert_counts(&body, 3).await;
}

#[tokio::test]
async fn a_declined_write_bounded_by_no_limit_counts_nothing() {
    let numbers: Vec<u32> = (0..20).collect();
    expand_entity(entity(&json!({"speed": {"type": "Property", "value": numbers}})), None)
        .await
        .expect("an unbounded expansion refuses no value");
}

#[tokio::test]
async fn a_declined_merge_fragment_counts_its_values() {
    let body = entity(&json!({"speed": {"type": "Property", "value": [1, 2, 3]}}));
    let (body, spec) = admitted(body);
    let engine = engine();
    let context = engine.expansion_context(&spec).await.expect("the context processes");
    let patch: EntityPatch<MergeMember> = sonic_rs::from_value(&body).expect("a typed fragment");
    let expansion = EntityExpansion::from_context(&engine, context);
    expansion
        .clone()
        .bounded_by(limit(3))
        .entity_patch(&patch, Normalization::MemberDeletions)
        .await
        .expect("the fragment is within the limit");
    assert_refused(expansion.bounded_by(limit(2)).entity_patch(&patch, Normalization::MemberDeletions).await, 2);
}

#[tokio::test]
async fn a_declined_attribute_fragment_counts_its_values() {
    let name = "https://example.org/speed";
    let (_, spec) = admitted(json!({"@context": declining_context(&[name])}));
    let engine = engine();
    let context = engine.expansion_context(&spec).await.expect("the context processes");
    let written = RawJson::validated(json!({"type": "Property", "value": [1, 2, 3]}).to_string()).expect("a JSON text");
    let member = MergeMember::from_fragment_node("speed", ProducedNode::fragment(written.piece())).expect("a typed fragment");
    let attribute: AttributeName = name.parse().expect("an attribute name");
    let expansion = EntityExpansion::from_context(&engine, context);
    expansion
        .clone()
        .bounded_by(limit(3))
        .attribute(&attribute, &member)
        .await
        .expect("the fragment is within the limit");
    assert_refused(expansion.bounded_by(limit(2)).attribute(&attribute, &member).await, 2);
}

#[tokio::test]
async fn the_scope_of_a_fragment_counts_each_path_and_its_deletion_once() {
    let context = engine().expansion_context(&ContextSpec::core_only()).await.expect("the core context processes");
    let scopes: EntityPatch<MergeMember> = sonic_rs::from_value(&json!({"scope": ["/a", "/b", "/c"]})).expect("a typed fragment");
    ModelCensus::new(limit(3), None, &context)
        .entity_patch(&scopes)
        .expect("three scopes within three");
    assert_refused(ModelCensus::new(limit(2), None, &context).entity_patch(&scopes), 2);
    let deleted: EntityPatch<MergeMember> = sonic_rs::from_value(&json!({"scope": "urn:ngsi-ld:null"})).expect("a typed fragment");
    ModelCensus::new(limit(1), None, &context)
        .entity_patch(&deleted)
        .expect("a deletion counts once");
}

/// The walk counts the value object and the one JSON literal a term typed
/// `@json` keeps its value as, as the document census does.
#[tokio::test]
async fn a_value_kept_as_one_json_literal_counts_once_beside_an_attribute_the_walk_declines() {
    let body = nesting_entity(
        &json!({"blob": {"@id": "https://example.org/blob", "@type": "@json"}}),
        &json!({"speed": {"type": "Property", "value": {"blob": numbers(20)}}}),
    );
    assert_counts(&body, NESTED_VALUES + 2).await;
}

/// The walk counts the value object and the one number kept: expansion drops
/// the member written under a term the context maps to null.
#[tokio::test]
async fn a_member_the_context_drops_counts_nothing_beside_an_attribute_the_walk_declines() {
    let body = nesting_entity(
        &json!({"dropped": null}),
        &json!({"speed": {"type": "Property", "value": {"dropped": numbers(20), "kept": 1}}}),
    );
    assert_counts(&body, NESTED_VALUES + 2).await;
}

/// The walk counts the list object and its three items.
#[tokio::test]
async fn the_items_of_a_list_object_count_beside_an_attribute_the_walk_declines() {
    let body = nesting_entity(&json!({}), &json!({"speed": {"type": "Property", "value": {"@list": [1, 2, 3]}}}));
    assert_counts(&body, NESTED_VALUES + 4).await;
}

/// The walk counts the three numbers under `a` before it declines the alias
/// beside them; the attribute is then counted from its written form alone:
/// its value object, the three numbers, the object under the alias and its
/// number.
#[tokio::test]
async fn what_the_walk_counted_before_declining_an_attribute_is_not_counted_twice() {
    let body = nesting_entity(
        &json!({}),
        &json!({"speed": {"type": "Property", "value": {"a": [1, 2, 3], "nesting": {"b": 1}}}}),
    );
    assert_counts(&body, NESTED_VALUES + 6).await;
}

/// JSON-LD 1.1 expansion reads the members of the entity under the
/// type-scoped context of its type, which gives `speed` a property-scoped
/// context where `blob` is not typed `@json`: the twenty numbers are expanded,
/// so the attribute counts from its written form, its value object and the
/// twenty numbers.
#[tokio::test]
async fn an_entity_whose_type_declares_a_scoped_context_is_counted_from_its_written_form() {
    let body = nesting_entity(
        &json!({
            "blob": {"@id": "https://example.org/blob", "@type": "@json"},
            "Car": {
                "@id": "https://example.org/Car",
                "@context": {"speed": {"@id": "https://example.org/speed", "@context": {"blob": {"@id": "https://example.org/blob"}}}}
            }
        }),
        &json!({"speed": {"type": "Property", "value": {"blob": numbers(20)}}}),
    );
    assert_counts(&body, NESTED_VALUES + 21).await;
}

/// The walk counts the value object and the one JSON literal of `speed`.
#[tokio::test]
async fn a_merge_fragment_counts_an_attribute_the_walk_reads_as_the_walk_counts_it() {
    let (body, spec) = admitted(nesting_entity(
        &json!({"blob": {"@id": "https://example.org/blob", "@type": "@json"}}),
        &json!({"speed": {"type": "Property", "value": {"blob": numbers(20)}}}),
    ));
    let engine = engine();
    let context = engine.expansion_context(&spec).await.expect("the context processes");
    let patch: EntityPatch<MergeMember> = sonic_rs::from_value(&body).expect("a typed fragment");
    let expansion = EntityExpansion::from_context(&engine, context);
    let values = NESTED_VALUES + 2;
    expansion
        .clone()
        .bounded_by(limit(values))
        .entity_patch(&patch, Normalization::MemberDeletions)
        .await
        .expect("the fragment is within the limit");
    assert_refused(
        expansion
            .bounded_by(limit(values - 1))
            .entity_patch(&patch, Normalization::MemberDeletions)
            .await,
        values - 1,
    );
}

/// ETSI GS CIM 009 clause 5.5.7: the transport reads the body without an
/// attribute the context maps to null, so a write the walk declines, whose
/// type declares a scoped context and is counted from its written form, counts
/// none of that attribute's values; the same attribute under a term the
/// context keeps counts every one.
#[tokio::test]
async fn an_attribute_the_context_maps_to_null_counts_nothing_against_the_entity_value_limit() {
    let written = |name: &str| {
        let mut body = json!({
            "id": "urn:ngsi-ld:Car:1",
            "type": "Car",
            "@context": [{
                "speed": {"@id": "https://example.org/declined/speed", "@context": {"@propagate": false}},
                "dropped": null,
                "Car": {"@id": "https://example.org/Car", "@context": {"x": "https://example.org/x"}}
            }],
            "speed": {"type": "Property", "value": 1}
        });
        body.as_object_mut()
            .expect("an object")
            .insert(name, json!({"type": "Property", "value": numbers(20)}));
        body
    };
    expand_read_entity(written("dropped"), 5).await.expect("the dropped attribute counts nothing");
    assert_refused(expand_read_entity(written("held"), 5).await, 5);
}
