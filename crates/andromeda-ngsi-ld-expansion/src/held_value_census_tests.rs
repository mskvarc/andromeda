//! A value member written under a term that redefines its core term is held
//! as written for the JSON-LD processor, and the typed walk declines the
//! instance holding it. It is counted against the entity value limit before the
//! processor expands it (clause 6.3.2): a Property `value` or `valueList` as
//! the walk counts the value it expands under that term, the other value
//! members by the census rule of each.

use crate::{
    declined_value_tests::{assert_refused, limit, numbers},
    entity_expansion::EntityExpansion,
    error::ExpansionError,
    expansion_fixture::engine,
    model_census::ModelCensus,
    normalization::Normalization,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::{
    attribute::{
        instance::{Attribute, AttributeValue},
        merge_member::MergeMember,
        written_attribute::WrittenAttribute,
    },
    entity::{Entity, EntityPatch},
    request_body::RequestBody,
};
use andromeda_ngsi_ld_representation::payload_budget::{GeometryOwner, PayloadBudgetExceeded};
use sonic_rs::{JsonValueMutTrait, Value, json};
use std::num::NonZeroUsize;

/// The IRI of the core term `value`.
const HAS_VALUE: &str = "https://uri.etsi.org/ngsi-ld/hasValue";

/// The IRI of the core term `valueList`.
const HAS_VALUE_LIST: &str = "https://uri.etsi.org/ngsi-ld/hasValueList";

/// The IRI of the core term `object`.
const HAS_OBJECT: &str = "https://uri.etsi.org/ngsi-ld/hasObject";

/// The IRI of the core term `objectList`.
const HAS_OBJECT_LIST: &str = "https://uri.etsi.org/ngsi-ld/hasObjectList";

/// The IRI of the core term `vocab`.
const HAS_VOCAB: &str = "https://uri.etsi.org/ngsi-ld/hasVocab";

/// The IRI of the core term `languageMap`.
const HAS_LANGUAGE_MAP: &str = "https://uri.etsi.org/ngsi-ld/hasLanguageMap";

/// The IRI of the core term `json`.
const HAS_JSON: &str = "https://uri.etsi.org/ngsi-ld/hasJSON";

/// The IRI of the core term `scope`.
const SCOPE: &str = "https://uri.etsi.org/ngsi-ld/scope";

/// A body context defining `v` for `hasValue` with a `@list` container.
fn list_value_context() -> Value {
    json!({"v": {"@id": HAS_VALUE, "@container": "@list"}})
}

/// The expansion of a request under the body context `context`.
async fn prepared<'e>(engine: &'e JsonLdEngine, context: &Value) -> EntityExpansion<'e> {
    let spec = ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("an admissible context"));
    EntityExpansion::prepare(engine, &spec).await.expect("the context processes")
}

/// `body` read as the transport reads a request under the context of
/// `expansion`, a member written under a term redefining its core term held as
/// written.
fn read<T: RequestBody>(expansion: &EntityExpansion<'_>, body: &Value) -> T {
    T::from_request_text(body.to_string().as_bytes(), expansion.context().reading()).expect("the body reads")
}

/// An entity whose one attribute `a` is `attribute`.
fn entity_body(attribute: &Value) -> Value {
    json!({"id": "urn:ngsi-ld:Thing:held", "type": "Thing", "a": attribute})
}

/// Whether an instance of `member`, or of one of its sub-attributes, holds a
/// member as written.
fn holds(member: &AttributeValue) -> bool {
    let instance_holds = |instance: &Attribute| !instance.common().redefined.is_empty() || instance.common().sub_attributes.values().any(holds);
    match member {
        AttributeValue::Single(instance) => instance_holds(instance),
        AttributeValue::Multiple(instances) => instances.iter().any(instance_holds),
        AttributeValue::NgsiLdNull => false,
    }
}

/// Whether an instance of the merge member `member` holds a member as written.
fn merge_holds(member: &MergeMember) -> bool {
    match member {
        MergeMember::Single(instance) => !instance.redefined.is_empty(),
        MergeMember::Multiple(instances) => instances.iter().any(|instance| !instance.redefined.is_empty()),
        MergeMember::NgsiLdNull => false,
    }
}

/// The entity whose attribute `a` is `attribute`, read under `expansion`,
/// asserting that it holds a member as written.
fn held_entity(expansion: &EntityExpansion<'_>, attribute: &Value) -> Entity<AttributeValue> {
    let entity: Entity<AttributeValue> = read(expansion, &entity_body(attribute));
    assert!(entity.attribute_members().any(|(_name, member)| holds(member)), "{attribute} holds no member");
    entity
}

/// Assert that the entity whose attribute `a` is `attribute`, under the body
/// context `context`, is admitted at `values` values and refused at one fewer.
async fn assert_counts(context: &Value, attribute: &Value, values: usize) {
    let engine = engine();
    let expansion = prepared(&engine, context).await;
    let entity = held_entity(&expansion, attribute);
    expansion
        .clone()
        .bounded_by(limit(values))
        .entity(&entity, Normalization::Entity)
        .await
        .expect("the write is within the limit");
    assert_refused(expansion.bounded_by(limit(values - 1)).entity(&entity, Normalization::Entity).await, values - 1);
}

/// Assert that the census counts `entity`, read under `expansion`, at `values`
/// values: admitted at them and refused at one fewer.
fn assert_census_counts(expansion: &EntityExpansion<'_>, entity: &Entity<AttributeValue>, values: usize) {
    ModelCensus::new(limit(values), None, expansion.context())
        .entity(entity)
        .expect("the write is within the limit");
    assert_refused(ModelCensus::new(limit(values - 1), None, expansion.context()).entity(entity), values - 1);
}

/// The list object the `@list` container wraps the numbers in, and the twenty
/// numbers.
#[tokio::test]
async fn a_value_held_under_a_list_term_counts_its_list_and_each_number() {
    assert_counts(&list_value_context(), &json!({"type": "Property", "v": numbers(20)}), 21).await;
}

/// A `@set` container alone defines `hasValue` faithfully, so it holds
/// nothing; a `@vocab` type mapping redefines it, and leaves each number one
/// value object.
#[tokio::test]
async fn a_value_held_under_a_term_typed_vocab_counts_each_number() {
    let context = json!({"v": {"@id": HAS_VALUE, "@type": "@vocab"}});
    assert_counts(&context, &json!({"type": "Property", "v": numbers(20)}), 20).await;
}

/// A term typed `@json` keeps the twenty numbers as one JSON literal, which
/// counts beside the number of the sub-attribute `s`.
#[tokio::test]
async fn a_value_held_under_a_term_typed_json_counts_once() {
    let context = json!({"v": {"@id": HAS_VALUE, "@type": "@json"}});
    let attribute = json!({"type": "Property", "v": numbers(20), "s": {"type": "Property", "value": 1}});
    assert_counts(&context, &attribute, 2).await;
}

/// The list object, the node it holds, the one JSON literal `blob` keeps its
/// twenty numbers as, and the number under `n`.
#[tokio::test]
async fn a_structured_value_held_under_a_list_term_counts_as_its_context_expands_it() {
    let context = json!({
        "v": {"@id": HAS_VALUE, "@container": "@list"},
        "blob": {"@id": "https://example.org/blob", "@type": "@json"}
    });
    assert_counts(&context, &json!({"type": "Property", "v": {"blob": numbers(20), "n": 1}}), 4).await;
}

/// The outer list object and twenty inner ones: an array inside a list is a
/// list of its own.
#[tokio::test]
async fn empty_arrays_held_under_a_list_term_count_one_list_each() {
    let empty: Vec<Vec<u32>> = vec![Vec::new(); 20];
    assert_counts(&list_value_context(), &json!({"type": "Property", "v": empty}), 21).await;
}

/// The list object and the twenty numbers.
#[tokio::test]
async fn a_value_list_held_under_a_redefining_term_counts_its_list_and_each_item() {
    let context = json!({"vl": {"@id": HAS_VALUE_LIST, "@container": "@list", "@type": "@vocab"}});
    assert_counts(&context, &json!({"type": "ListProperty", "vl": numbers(20)}), 21).await;
}

/// One value per target.
#[tokio::test]
async fn an_object_held_under_a_redefining_term_counts_each_target() {
    let context = json!({"o": {"@id": HAS_OBJECT, "@type": "@vocab"}});
    let targets: Vec<String> = (0..20).map(|target| format!("urn:ngsi-ld:Target:{target}")).collect();
    assert_counts(&context, &json!({"type": "Relationship", "o": targets}), 20).await;
}

/// The list and each entry, never the node and the reference an entry written
/// normalized expands to.
#[tokio::test]
async fn an_object_list_held_under_a_redefining_term_counts_the_list_and_each_entry() {
    let context = json!({"ol": {"@id": HAS_OBJECT_LIST, "@container": "@list", "@type": "@id"}});
    let entries: Vec<Value> = (0..20).map(|target| json!({"object": format!("urn:ngsi-ld:Target:{target}")})).collect();
    assert_counts(&context, &json!({"type": "ListRelationship", "ol": entries}), 21).await;
}

/// One value per term.
#[tokio::test]
async fn a_vocab_held_under_a_redefining_term_counts_each_term() {
    let context = json!({"vo": {"@id": HAS_VOCAB, "@type": "@id"}});
    let terms: Vec<String> = (0..20).map(|term| format!("https://example.org/term{term}")).collect();
    assert_counts(&context, &json!({"type": "VocabProperty", "vo": terms}), 20).await;
}

/// The map and each of its twenty strings.
#[tokio::test]
async fn a_language_map_held_under_a_redefining_term_counts_the_map_and_each_string() {
    let context = json!({"lm": {"@id": HAS_LANGUAGE_MAP, "@container": "@language", "@direction": "ltr"}});
    let strings: Vec<String> = (0..10).map(|string| format!("s{string}")).collect();
    assert_counts(&context, &json!({"type": "LanguageProperty", "lm": {"en": strings, "fr": strings}}), 21).await;
}

/// The walk declines an `@index` container, so the value counts from its
/// written form: the object, the three numbers under `a` and the one under
/// `b`, where the census counts the four numbers alone. The processor's
/// reading of an indexed value is no NGSI-LD value, so the count is taken
/// without it.
#[tokio::test]
async fn a_value_held_under_a_term_the_walk_declines_counts_from_its_written_form() {
    let engine = engine();
    let expansion = prepared(&engine, &json!({"v": {"@id": HAS_VALUE, "@container": "@index"}})).await;
    let entity = held_entity(&expansion, &json!({"type": "Property", "v": {"a": [1, 2, 3], "b": 4}}));
    assert_census_counts(&expansion, &entity, 5);
}

/// JSON-LD 1.1 expansion reads the members of the entity under the
/// type-scoped context of its type, which the walk does not model, so the
/// held value counts from its written form: the twenty numbers, without the
/// list object the census counts besides.
#[tokio::test]
async fn a_value_held_in_an_entity_whose_type_declares_a_scoped_context_counts_from_its_written_form() {
    let context = json!({
        "v": {"@id": HAS_VALUE, "@container": "@list"},
        "Thing": {"@id": "https://example.org/Thing", "@context": {"x": "https://example.org/x"}}
    });
    assert_counts(&context, &json!({"type": "Property", "v": numbers(20)}), 20).await;
}

/// The number of the attribute and the list object and twenty numbers of its
/// sub-attribute.
#[tokio::test]
async fn a_value_held_by_a_sub_attribute_counts_as_the_walk_expands_it() {
    let attribute = json!({"type": "Property", "value": 1, "s": {"type": "Property", "v": numbers(20)}});
    assert_counts(&list_value_context(), &attribute, 22).await;
}

/// The list object and the twenty numbers.
#[tokio::test]
async fn a_value_held_by_a_merge_fragment_counts_its_list_and_each_number() {
    let engine = engine();
    let expansion = prepared(&engine, &list_value_context()).await;
    let patch: EntityPatch<MergeMember> = read(&expansion, &json!({"a": {"type": "Property", "v": numbers(20)}}));
    assert!(
        patch.attribute_members().any(|(_name, member)| merge_holds(member)),
        "the fragment holds no member"
    );
    expansion
        .clone()
        .bounded_by(limit(21))
        .entity_patch(&patch, Normalization::MemberDeletions)
        .await
        .expect("the fragment is within the limit");
    assert_refused(expansion.bounded_by(limit(20)).entity_patch(&patch, Normalization::MemberDeletions).await, 20);
}

/// The list object and the twenty numbers.
#[tokio::test]
async fn a_value_held_by_an_attribute_fragment_counts_its_list_and_each_number() {
    let engine = engine();
    let expansion = prepared(&engine, &list_value_context()).await;
    let attribute: AttributeName = "https://example.org/a".parse().expect("an attribute name");
    let written: WrittenAttribute = read(&expansion, &json!({"type": "Property", "v": numbers(20)}));
    let member: MergeMember = written.read(&attribute, expansion.context().reading()).expect("a typed fragment");
    assert!(merge_holds(&member), "the fragment holds no member");
    expansion
        .clone()
        .bounded_by(limit(21))
        .attribute(&attribute, &member)
        .await
        .expect("the fragment is within the limit");
    assert_refused(expansion.bounded_by(limit(20)).attribute(&attribute, &member).await, 20);
}

/// One value per scope, beside the one number of `a`.
#[tokio::test]
async fn a_scope_held_under_a_redefining_term_counts_each_scope() {
    let engine = engine();
    let expansion = prepared(&engine, &json!({"sc": {"@id": SCOPE, "@type": "@vocab"}})).await;
    let scopes: Vec<String> = (0..20).map(|scope| format!("/s{scope}")).collect();
    let mut body = entity_body(&json!({"type": "Property", "value": 1}));
    body.as_object_mut().expect("an object").insert(&"sc", json!(scopes));
    let entity: Entity<AttributeValue> = read(&expansion, &body);
    assert!(
        entity.scope.is_none() && entity.redefined.iter().any(|member| member.core() == "scope"),
        "the entity holds no scope"
    );
    assert_census_counts(&expansion, &entity, 21);
}

/// A geometry is bounded by the position limit, held as written or not, and
/// counts nothing; a `json` held under a term typed `@json` with a `@list`
/// container counts as the walk expands it, one literal: the two numbers of
/// `a` and the literal count.
#[tokio::test]
async fn a_geometry_held_under_a_redefining_term_counts_nothing_and_a_json_literal_once() {
    let engine = engine();
    let context = json!({
        "g": {"@id": HAS_VALUE, "@context": {"x": "https://example.org/x"}},
        "j": {"@id": HAS_JSON, "@type": "@json", "@container": "@list"}
    });
    let expansion = prepared(&engine, &context).await;
    let mut body = entity_body(&json!({"type": "Property", "value": [1, 2]}));
    let members = body.as_object_mut().expect("an object");
    members.insert(&"geo", json!({"type": "GeoProperty", "g": {"type": "Point", "coordinates": [1, 2]}}));
    members.insert(&"doc", json!({"type": "JsonProperty", "j": numbers(20)}));
    let entity: Entity<AttributeValue> = read(&expansion, &body);
    let mut held: Vec<&str> = entity
        .attribute_members()
        .filter(|(_name, member)| holds(member))
        .map(|(name, _member)| name)
        .collect();
    held.sort_unstable();
    pretty_assertions::assert_eq!(held, ["doc", "geo"]);
    assert_census_counts(&expansion, &entity, 3);
}

/// The IRI of the core term `unitCode`.
const UNIT_CODE: &str = "https://uri.etsi.org/ngsi-ld/unitCode";

/// A `unitCode` has no census rule of its own, so one held under a `@list`
/// term counts as a held `value` does: the list object and each of its twenty
/// codes, beside the Property's one value.
#[tokio::test]
async fn a_unit_code_held_under_a_list_term_counts_its_list_and_each_code() {
    let engine = engine();
    let expansion = prepared(&engine, &json!({"uc": {"@id": UNIT_CODE, "@container": "@list"}})).await;
    let entity = held_entity(&expansion, &json!({"type": "Property", "value": 1, "uc": vec!["C62"; 20]}));
    assert_census_counts(&expansion, &entity, 22);
}

/// The IRI of the core term `location`.
const LOCATION: &str = "https://uri.etsi.org/ngsi-ld/location";

/// The fewest values, up to 100, at which `census` admits a write.
fn admitted_at(census: impl Fn(&ModelCensus<'_>) -> Result<(), ExpansionError>, expansion: &EntityExpansion<'_>) -> Option<usize> {
    (1..=100).find(|&values| census(&ModelCensus::new(limit(values), None, expansion.context())).is_ok())
}

/// A `location` held at the top of an entity under a term typed `@id` is read
/// as the `GeoProperty` it stands for, so its sub-attribute of twenty numbers
/// counts as it does written under `location`, in an entity and in a merge
/// fragment, and its geometry counts nothing.
#[tokio::test]
async fn a_location_held_under_a_redefining_term_counts_as_the_attribute_it_stands_for() {
    let engine = engine();
    let attribute = json!({
        "type": "GeoProperty",
        "value": {"type": "Point", "coordinates": [0, 0]},
        "note": {"type": "Property", "value": numbers(20)}
    });
    let core = prepared(&engine, &json!({"unrelated": "https://example.org/unrelated"})).await;
    let written: Entity<AttributeValue> = read(&core, &json!({"id": "urn:ngsi-ld:Thing:held", "type": "Thing", "location": attribute}));
    let counted = admitted_at(|census| census.entity(&written), &core).expect("the entity is admitted within 100 values");
    pretty_assertions::assert_eq!(counted, 20, "the twenty numbers count, the geometry none");

    let held = prepared(&engine, &json!({"loc": {"@id": LOCATION, "@type": "@id"}})).await;
    let entity: Entity<AttributeValue> = read(&held, &json!({"id": "urn:ngsi-ld:Thing:held", "type": "Thing", "loc": attribute}));
    let patch: EntityPatch<MergeMember> = read(&held, &json!({"loc": attribute}));
    assert!(!entity.redefined.is_empty() && !patch.redefined.is_empty(), "the location is held as written");
    pretty_assertions::assert_eq!(admitted_at(|census| census.entity(&entity), &held), Some(counted));
    pretty_assertions::assert_eq!(admitted_at(|census| census.entity_patch(&patch), &held), Some(counted));
}

/// A census whose geometries held as written may hold `positions` positions.
fn geometry_census<'x>(expansion: &'x EntityExpansion<'_>, positions: usize) -> ModelCensus<'x> {
    let positions = GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit"));
    ModelCensus::new(limit(1_000), Some(positions), expansion.context())
}

/// A geometry held under a term for `hasValue` typed `@id` is held to the
/// position limit from its text: a `MultiPoint` of eleven positions, and a
/// collection of two of five and six positions, pass a limit of ten and
/// are refused naming the limit and the attribute, and meet a limit of
/// eleven; the census without a position limit holds them to nothing.
#[tokio::test]
async fn a_geometry_held_under_a_redefining_term_is_held_to_the_position_limit_from_its_text() {
    let engine = engine();
    let expansion = prepared(&engine, &json!({"g": {"@id": HAS_VALUE, "@type": "@id"}})).await;
    let points = |count: usize| json!({"type": "MultiPoint", "coordinates": (0..count).map(|index| [index, 0]).collect::<Vec<_>>()});
    let collection = json!({"type": "GeometryCollection", "geometries": [points(5), points(6)]});
    for geometry in [points(11), collection] {
        let entity = held_entity(&expansion, &json!({"type": "GeoProperty", "g": geometry}));
        geometry_census(&expansion, 11).entity(&entity).expect("eleven positions within eleven");
        ModelCensus::new(limit(1_000), None, expansion.context())
            .entity(&entity)
            .expect("no position limit");
        let refused = geometry_census(&expansion, 10).entity(&entity);
        assert!(
            matches!(
                &refused,
                Err(ExpansionError::PayloadBudget(PayloadBudgetExceeded::GeometryPositions { owner: GeometryOwner::Attribute(name), limit }))
                    if name.as_str() == "a" && limit.get() == 10
            ),
            "{geometry}: {refused:?}"
        );
    }
}

/// The IRI of the core term `entity`.
const ENTITY: &str = "https://uri.etsi.org/ngsi-ld/entity";

/// The answer to `entity` under `expansion` without the census and with it,
/// which refuses an inline Linked Entity before the processor is handed it.
async fn answers(expansion: &EntityExpansion<'_>, entity: &Entity<AttributeValue>) -> (String, String) {
    let processed = expansion.clone().entity(entity, Normalization::Entity).await;
    let counted = expansion.clone().bounded_by(limit(1_000)).entity(entity, Normalization::Entity).await;
    (format!("{processed:?}"), format!("{counted:?}"))
}

/// Clauses 4.5.3.2 and 4.5.22.2: a write never carries an inline Linked
/// Entity, typed or held under a term that redefines `entity`, and the census
/// refuses it as the reading of the expanded write does.
#[tokio::test]
async fn an_inline_linked_entity_is_refused_by_the_census_as_the_expanded_write_is() {
    let engine = engine();
    let inline = json!({"id": "urn:ngsi-ld:T:1", "type": "T", "p": {"type": "Property", "value": numbers(20)}});
    let core = prepared(&engine, &json!({"unrelated": "https://example.org/unrelated"})).await;
    let typed: Entity<AttributeValue> = read(
        &core,
        &entity_body(&json!({"type": "Relationship", "object": "urn:ngsi-ld:T:1", "entity": inline})),
    );
    let listed: Entity<AttributeValue> = read(
        &core,
        &entity_body(&json!({"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:T:1"}], "entityList": [inline]})),
    );
    let redefining = prepared(&engine, &json!({"ent": {"@id": ENTITY, "@type": "@id"}})).await;
    let held = held_entity(&redefining, &json!({"type": "Relationship", "object": "urn:ngsi-ld:T:1", "ent": inline}));
    for (expansion, entity) in [(&core, &typed), (&core, &listed), (&redefining, &held)] {
        let (processed, counted) = answers(expansion, entity).await;
        assert!(counted.contains("OutputOnlyMember"), "{counted}");
        pretty_assertions::assert_eq!(counted, processed);
    }
}

/// A merge fragment whose instance holds an inline Linked Entity under a term
/// that redefines `entity` is refused by the census as the reading of the
/// expanded fragment refuses it.
#[tokio::test]
async fn a_merge_fragment_holding_an_inline_linked_entity_is_refused_by_the_census_as_the_expanded_fragment_is() {
    let engine = engine();
    let expansion = prepared(&engine, &json!({"ent": {"@id": ENTITY, "@type": "@id"}})).await;
    let inline = json!({"id": "urn:ngsi-ld:T:1", "type": "T"});
    let patch: EntityPatch<MergeMember> = read(&expansion, &json!({"a": {"type": "Relationship", "object": "urn:ngsi-ld:T:1", "ent": inline}}));
    assert!(
        patch.attribute_members().any(|(_name, member)| merge_holds(member)),
        "the fragment holds the inline entity"
    );
    let processed = expansion.clone().entity_patch(&patch, Normalization::Entity).await;
    let counted = expansion.bounded_by(limit(1_000)).entity_patch(&patch, Normalization::Entity).await;
    pretty_assertions::assert_eq!(format!("{counted:?}"), format!("{processed:?}"));
}

/// A value the walk declines for an alias of `@nest` is counted from its
/// written form under the request's `@list` containers: the twenty empty
/// arrays under the `@list` term `l` are twenty lists in the list `l` makes,
/// so the count passes twenty, where an array is the values of its elements
/// under no context and they count nothing.
#[tokio::test]
async fn a_declined_value_counts_each_list_its_list_terms_make_at_any_depth() {
    let engine = engine();
    let expansion = prepared(
        &engine,
        &json!({"nesting": "@nest", "l": {"@id": "https://example.org/l", "@container": "@list"}}),
    )
    .await;
    let lists = vec![json!([]); 20];
    for value in [json!({"nesting": {"b": 1}, "l": lists}), json!({"nesting": {"b": 1}, "deep": {"l": lists}})] {
        let entity: Entity<AttributeValue> = read(&expansion, &entity_body(&json!({"type": "Property", "value": value})));
        let counted = admitted_at(|census| census.entity(&entity), &expansion).expect("admitted within 100 values");
        assert!(counted > 21, "{value}: the twenty lists and the list holding them count, got {counted}");
    }
}
