//! The remembered term selection held to the JSON-LD library.
//!
//! Every remembered answer is compared with the library's direct answer for the
//! same value, and the values asked about one member are chosen so that each
//! distinction a shape draws changes the term the library selects.

use crate::{
    compacted::Compacted,
    compacted_type::CompactedType,
    differential_tests::offline_engine,
    node_target::{NodeTarget, node_identifier},
    reserved_terms::{IriTerm, ReservedMember},
    selected_for::{Property, TypeName},
    selection::{KeyScope, Selection},
    term_context::TermContext,
    undecidable::Undecidable,
    value_shape::ValueShape,
};
use andromeda_json_literal::{JsonLiteral, processor_json::processor_string};
use andromeda_jsonld::{context_spec::ContextSpec, engine::options::IdentifierCompaction};
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use jsonld::{
    BlankIdBuf,
    Direction,
    IriBuf,
    LangString,
    Term,
    Value,
    compaction::{ValueHint, ValueKind},
    object::Literal,
    syntax::LenientLangTagBuf,
};
use sonic_rs::{Value as Json, json};
use std::sync::Arc;

/// The member every shape is asked about.
const MEMBER: &str = "https://example.org/m";

/// The member whose `@index` term the walk leaves to the processor.
const INDEXED_MEMBER: &str = "https://example.org/n";

/// A term naming its own IRI, which a node reference's `@id` can be.
const THING: &str = "https://example.org/Thing";

/// A context selecting a different term of [`MEMBER`] for each shape of value.
fn shape_terms() -> Json {
    json!({
        "txt": MEMBER,
        "ref": {"@id": MEMBER, "@type": "@id"},
        "voc": {"@id": MEMBER, "@type": "@vocab"},
        "js": {"@id": MEMBER, "@type": "@json"},
        "dt": {"@id": MEMBER, "@type": "https://uri.etsi.org/ngsi-ld/DateTime"},
        "en": {"@id": MEMBER, "@language": "en"},
        "rtl": {"@id": MEMBER, "@language": "ar", "@direction": "rtl"},
        "lst": {"@id": MEMBER, "@container": "@list"},
        "idx": {"@id": INDEXED_MEMBER, "@container": "@index"},
        "nt": INDEXED_MEMBER,
        "Thing": THING
    })
}

/// The terms of `context`, processed as a request context.
async fn terms_under(context: &Json) -> TermContext {
    let spec = ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("an admissible context"));
    let engine = offline_engine();
    TermContext::new(
        engine.compactor(&spec).processed_context().await.expect("the context processes"),
        IdentifierCompaction::Whole,
    )
}

/// The terms of the core context alone.
async fn core_terms() -> TermContext {
    let engine = offline_engine();
    TermContext::new(
        engine
            .compactor(&ContextSpec::core_only())
            .processed_context()
            .await
            .expect("the core context processes"),
        IdentifierCompaction::Whole,
    )
}

/// The key a selection gives, as text.
fn key_of(selection: &Selection) -> Result<Option<String>, Undecidable> {
    selection
        .as_ref()
        .map(|selected| selected.as_ref().map(|selected| selected.key().to_string()))
        .map_err(|reason| *reason)
}

/// The term the library selects for `member` and `value`, asked directly.
fn direct(terms: &TermContext, member: &str, value: ValueShape<'_>) -> Result<Option<String>, Undecidable> {
    let hint = value.hint()?;
    terms
        .property_key(&Term::Id(node_identifier(member)), hint)
        .map(|key| key.map(|key| key.to_string()))
}

/// The remembered key of `member` for `value`, held to the library's direct
/// answer.
fn remembered(terms: &TermContext, member: &str, value: ValueShape<'_>) -> Result<Option<String>, Undecidable> {
    let selected = key_of(&terms.select(Property::Member(member), value));
    pretty_assertions::assert_eq!(selected, direct(terms, member, value), "{value:?}");
    selected
}

/// A plain string value object.
fn plain(text: &str) -> Value<IriBuf> {
    Value::Literal(Literal::String(text.into()), None)
}

/// A string value object of `datatype`.
fn typed(text: &str, datatype: &str) -> Value<IriBuf> {
    Value::Literal(Literal::String(text.into()), Some(IriBuf::new(datatype.to_owned()).expect("an IRI")))
}

/// A string in `language`, in `direction` when given.
fn tagged(text: &str, language: &str, direction: Option<Direction>) -> Value<IriBuf> {
    let string = LangString::new(text.into(), Some(LenientLangTagBuf::from(language.to_owned())), direction).expect("a language-tagged string");
    Value::LangString(string)
}

/// A node reference to `id`.
fn reference(id: &str) -> NodeTarget {
    NodeTarget::Owned(Term::Id(node_identifier(id)))
}

#[tokio::test]
async fn a_second_selection_of_one_member_and_shape_is_the_remembered_term() {
    let core = core_terms().await;
    let value = plain("x");
    let first = core.select(Property::Reserved(ReservedMember::Value), ValueShape::Value(&value));
    let second = core.select(Property::Reserved(ReservedMember::Value), ValueShape::Value(&value));
    pretty_assertions::assert_eq!(key_of(&first), Ok(Some("value".to_owned())));
    let (Ok(Some(first)), Ok(Some(second))) = (first, second) else {
        panic!("value has a key under the core context");
    };
    assert!(Arc::ptr_eq(first.key().text(), second.key().text()), "the second key is the remembered one");

    let shaped = terms_under(&shape_terms()).await;
    let first = shaped.select(Property::Member(MEMBER), ValueShape::Value(&value));
    let second = shaped.select(Property::Member(MEMBER), ValueShape::Value(&value));
    pretty_assertions::assert_eq!(key_of(&first), Ok(Some("txt".to_owned())));
    pretty_assertions::assert_eq!(key_of(&first), direct(&shaped, MEMBER, ValueShape::Value(&value)));
    let (Ok(Some(first)), Ok(Some(second))) = (first, second) else {
        panic!("the member has a key");
    };
    assert!(Arc::ptr_eq(first.key().text(), second.key().text()), "the second key is the remembered one");
}

#[tokio::test]
async fn the_value_kind_selects_its_term() {
    let terms = terms_under(&shape_terms()).await;
    let json = Value::Json(processor_string("x"));
    pretty_assertions::assert_eq!(remembered(&terms, MEMBER, ValueShape::Value(&plain("x"))), Ok(Some("txt".to_owned())));
    pretty_assertions::assert_eq!(remembered(&terms, MEMBER, ValueShape::Value(&json)), Ok(Some("js".to_owned())));
    pretty_assertions::assert_eq!(remembered(&terms, MEMBER, ValueShape::Node(None)), Ok(Some("ref".to_owned())));
}

#[tokio::test]
async fn the_datatype_selects_its_term() {
    let terms = terms_under(&shape_terms()).await;
    let integer = typed("7", "http://www.w3.org/2001/XMLSchema#integer");
    let date_time = typed("2020-01-01T00:00:00Z", "https://uri.etsi.org/ngsi-ld/DateTime");
    pretty_assertions::assert_eq!(remembered(&terms, MEMBER, ValueShape::Value(&integer)), Ok(Some("txt".to_owned())));
    pretty_assertions::assert_eq!(remembered(&terms, MEMBER, ValueShape::Value(&date_time)), Ok(Some("dt".to_owned())));
    pretty_assertions::assert_eq!(remembered(&terms, MEMBER, ValueShape::Value(&integer)), Ok(Some("txt".to_owned())));
    pretty_assertions::assert_eq!(remembered(&terms, MEMBER, ValueShape::Value(&plain("x"))), Ok(Some("txt".to_owned())));
}

#[tokio::test]
async fn the_language_and_direction_select_their_term() {
    let terms = terms_under(&shape_terms()).await;
    pretty_assertions::assert_eq!(
        remembered(&terms, MEMBER, ValueShape::Value(&tagged("hello", "en", None))),
        Ok(Some("en".to_owned()))
    );
    pretty_assertions::assert_eq!(
        remembered(&terms, MEMBER, ValueShape::Value(&tagged("hallo", "de", None))),
        Ok(Some("txt".to_owned()))
    );
    pretty_assertions::assert_eq!(
        remembered(&terms, MEMBER, ValueShape::Value(&tagged("marhaba", "ar", Some(Direction::Rtl)))),
        Ok(Some("rtl".to_owned()))
    );
    pretty_assertions::assert_eq!(
        remembered(&terms, MEMBER, ValueShape::Value(&tagged("marhaba", "ar", None))),
        Ok(Some("txt".to_owned()))
    );
}

/// No value the walk writes carries `@index`, and every hint it builds is
/// unindexed; the library selects apart for an indexed value, so a remembered
/// term must never be asked for one.
#[tokio::test]
async fn an_indexed_value_selects_apart_from_its_unindexed_twin() {
    let terms = terms_under(&shape_terms()).await;
    let value = plain("x");
    let member = Term::Id(node_identifier(INDEXED_MEMBER));
    let indexed = terms.property_key(&member, ValueHint::indexed(ValueKind::Literal { datatype: None }));
    pretty_assertions::assert_eq!(indexed, Err(Undecidable::MapContainer));
    let hint = ValueShape::Value(&value).hint().expect("a hint");
    assert!(!hint.indexed, "the walk asks about unindexed values only");
    pretty_assertions::assert_eq!(remembered(&terms, INDEXED_MEMBER, ValueShape::Value(&value)), Ok(Some("nt".to_owned())));
}

#[tokio::test]
async fn an_id_that_is_a_term_selects_apart_from_one_that_is_not() {
    let thing = reference(THING);
    let entity = reference("urn:ngsi-ld:Thing:1");
    let forwards = terms_under(&shape_terms()).await;
    pretty_assertions::assert_eq!(remembered(&forwards, MEMBER, ValueShape::Node(Some(&thing))), Ok(Some("voc".to_owned())));
    pretty_assertions::assert_eq!(remembered(&forwards, MEMBER, ValueShape::Node(Some(&entity))), Ok(Some("ref".to_owned())));
    let backwards = terms_under(&shape_terms()).await;
    pretty_assertions::assert_eq!(remembered(&backwards, MEMBER, ValueShape::Node(Some(&entity))), Ok(Some("ref".to_owned())));
    pretty_assertions::assert_eq!(remembered(&backwards, MEMBER, ValueShape::Node(Some(&thing))), Ok(Some("voc".to_owned())));
}

#[tokio::test]
async fn an_empty_array_selects_as_a_node_without_id() {
    let terms = terms_under(&shape_terms()).await;
    let empty = terms.select(Property::Member(MEMBER), ValueShape::EmptyArray);
    let node = terms.select(Property::Member(MEMBER), ValueShape::Node(None));
    pretty_assertions::assert_eq!(key_of(&empty), direct(&terms, MEMBER, ValueShape::EmptyArray));
    let (Ok(Some(empty)), Ok(Some(node))) = (empty, node) else {
        panic!("the member has a key for both");
    };
    assert!(Arc::ptr_eq(empty.key().text(), node.key().text()), "both are remembered in one cell");
}

#[tokio::test]
async fn a_homogeneous_list_selects_as_its_one_item() {
    let terms = terms_under(&shape_terms()).await;
    let number: ValueKind<'_, IriBuf, BlankIdBuf> = ValueKind::Literal { datatype: None };
    let thing = node_identifier(THING);
    for items in [vec![number], vec![number, number, number]] {
        pretty_assertions::assert_eq!(remembered(&terms, MEMBER, ValueShape::List(&items)), Ok(Some("lst".to_owned())));
    }
    let mixed = [number, ValueKind::Node { id: Some(&thing) }];
    remembered(&terms, MEMBER, ValueShape::List(&mixed)).expect("the library answers a mixed list");
    remembered(&terms, MEMBER, ValueShape::List(&[])).expect("the library answers an empty list");
}

/// The walk compacts a value under a scoped term in the context the term's
/// scoped context makes, so it selects the term marked scoped; a name
/// compacted alone still leaves the term to the processor, and a type whose
/// term carries a type-scoped context is refused, every time it is asked.
#[tokio::test]
async fn a_scoped_term_is_selected_marked_scoped_and_a_type_scoped_type_is_remembered_as_refused() {
    let address = "https://uri.etsi.org/ngsi-ld/default-context/address";
    let vehicle = "https://uri.etsi.org/ngsi-ld/default-context/Vehicle";
    let terms = terms_under(&json!({
        "address": {"@id": address, "@context": {"street": "http://example.org/scoped/street"}},
        "Vehicle": {"@id": vehicle, "@context": {"speed": "http://example.org/scoped/speed"}}
    }))
    .await;
    for _ in 0..2 {
        let selected = terms
            .select(Property::Member(address), ValueShape::Node(None))
            .expect("the term is selected")
            .expect("a key");
        pretty_assertions::assert_eq!((selected.key().to_string(), selected.scope()), ("address".to_owned(), KeyScope::Scoped));
        pretty_assertions::assert_eq!(direct(&terms, address, ValueShape::Node(None)), Err(Undecidable::PropertyScopedContext));
        pretty_assertions::assert_eq!(terms.type_value(TypeName::Named(vehicle)), Err(Undecidable::TypeScopedContext));
    }
}

#[tokio::test]
async fn a_family_and_a_named_type_compact_once() {
    let core = core_terms().await;
    let hijacked = terms_under(&json!({"P": "https://uri.etsi.org/ngsi-ld/Property"})).await;
    let vehicle = "https://uri.etsi.org/ngsi-ld/default-context/Vehicle";
    pretty_assertions::assert_eq!(
        core.type_value(TypeName::Family(AttributeType::Property)),
        Ok(Some(CompactedType::Text(Arc::from("Property"))))
    );
    // Clause 5.5.7: the Core @context takes absolute precedence in
    // compaction, so a user term for the class IRI is never selected.
    pretty_assertions::assert_eq!(
        hijacked.type_value(TypeName::Family(AttributeType::Property)),
        Ok(Some(CompactedType::Text(Arc::from("Property"))))
    );
    let (Ok(Some(CompactedType::Name(first))), Ok(Some(CompactedType::Name(second)))) =
        (core.type_value(TypeName::Named(vehicle)), core.type_value(TypeName::Named(vehicle)))
    else {
        panic!("Vehicle compacts under the core context to a checked type name");
    };
    pretty_assertions::assert_eq!(first.as_str(), "Vehicle");
    assert!(Arc::ptr_eq(&first, &second), "the second type is the remembered one");
}

#[tokio::test]
async fn an_attribute_name_that_is_no_iri_has_no_key() {
    let core = core_terms().await;
    pretty_assertions::assert_eq!(key_of(&core.attribute_key("not an iri")), Ok(None));
    pretty_assertions::assert_eq!(
        key_of(&core.attribute_key("https://uri.etsi.org/ngsi-ld/default-context/speed")),
        Ok(Some("speed".to_owned()))
    );
    let null = plain("urn:ngsi-ld:null");
    pretty_assertions::assert_eq!(key_of(&core.select(Property::Attribute("not an iri"), ValueShape::Value(&null))), Ok(None));
}

#[tokio::test]
async fn a_named_text_is_parsed_once_and_its_references_compacted_once() {
    let core = core_terms().await;
    let vehicle = "https://uri.etsi.org/ngsi-ld/default-context/Vehicle";
    let (NodeTarget::Shared(first), NodeTarget::Shared(second)) = (core.named_target(vehicle), core.named_target(vehicle)) else {
        panic!("a named target is shared");
    };
    assert!(Arc::ptr_eq(&first, &second), "the name is parsed once");
    let target = NodeTarget::Shared(first);
    let Ok(Some(key)) = core.select(Property::Reserved(ReservedMember::ObjectType), ValueShape::Node(Some(&target))) else {
        panic!("objectType has a key under the core context");
    };
    let id = target.id().expect("a node identifier");
    let direct = core.node_reference(id, key.key()).map(|value| format!("{value:?}"));
    let (Ok(Compacted::String(once)), Ok(Compacted::String(twice))) = (core.reference_value(&target, &key), core.reference_value(&target, &key)) else {
        panic!("the reference compacts to a string");
    };
    pretty_assertions::assert_eq!(direct, Ok(format!("{:?}", Compacted::String(Arc::clone(&once)))));
    pretty_assertions::assert_eq!(&*once, "Vehicle");
    assert!(Arc::ptr_eq(&once, &twice), "the reference is compacted once");
}

#[tokio::test]
async fn a_datatype_is_an_iri_or_refused() {
    let core = core_terms().await;
    let integer = "http://www.w3.org/2001/XMLSchema#integer";
    pretty_assertions::assert_eq!(core.datatype(integer).map(|iri| iri.as_str().to_owned()), Ok(integer.to_owned()));
    pretty_assertions::assert_eq!(core.datatype("_:b0"), Err(Undecidable::UnrepresentableValue));
    pretty_assertions::assert_eq!(core.datatype("no iri"), Err(Undecidable::UnrepresentableValue));
}

#[tokio::test]
async fn a_reserved_member_with_an_open_shape_is_remembered_by_its_name() {
    let terms = terms_under(&json!({"ven": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@language": "en"}})).await;
    let english = tagged("hello", "en", None);
    let member: IriTerm = Term::Id(node_identifier("https://uri.etsi.org/ngsi-ld/hasValue"));
    let first = terms.select(Property::Reserved(ReservedMember::Value), ValueShape::Value(&english));
    let second = terms.select(Property::Reserved(ReservedMember::Value), ValueShape::Value(&english));
    let direct = terms
        .property_key(&member, ValueShape::Value(&english).hint().expect("a hint"))
        .map(|key| key.map(|key| key.to_string()));
    pretty_assertions::assert_eq!(key_of(&first), direct);
    // Clause 5.5.7: the core `value` is selected over the user term for
    // `hasValue` whose language would fit the value.
    pretty_assertions::assert_eq!(key_of(&first), Ok(Some("value".to_owned())));
    let (Ok(Some(first)), Ok(Some(second))) = (first, second) else {
        panic!("hasValue has a key");
    };
    assert!(Arc::ptr_eq(first.key().text(), second.key().text()), "the second key is the remembered one");
}
