use crate::{
    compact_node::{
        CompactNode,
        NodeShape,
        WalkedChildren,
        aliased_node::AliasedNode,
        bounded_piece::BoundedPiece,
        context_reading::ContextReading,
        null_spelling::is_member_ngsi_ld_null,
        produced_node::ProducedNode,
    },
    container_terms::{ContainerTerms, TermContainer},
    core_term_aliases::CoreTermAliases,
    expansion_key_terms::{ExpansionKeyTerms, TermReading},
    reading_members::reading_shape,
    value_budget::ValueBudget,
};
use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use sonic_rs::{Value, json};
use std::num::NonZeroUsize;

/// A document nesting arrays and objects four levels deep.
const DEEP: &str = r#"{"a": [1, {"b": [2, {"c": {"d": "x"}}]}], "e": null, "f": true}"#;

/// What [`summary`] makes of [`DEEP`] read as written.
const DEEP_SUMMARY: &str = r#"{a:[number,{b:[number,{c:{d:"x"}}]}],e:null,f:true}"#;

/// A budget of values no test document reaches.
pub(super) fn values() -> ValueBudget {
    ValueBudget::new(JsonValueLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit")))
}

/// A limit of `positions` positions per geometry.
pub(super) fn limit(positions: usize) -> GeometryPositionLimit {
    GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit"))
}

/// The text of `value` as raw JSON, the way a request hands it over.
fn raw(value: &Value) -> String {
    sonic_rs::to_string(value).expect("the fixture is JSON")
}

/// The text `text` as raw JSON, written as it stands.
fn written(text: &str) -> String {
    text.to_owned()
}

/// A shape, summarised as text for comparison.
fn summary<'n, N: CompactNode<'n>>(node: N) -> String {
    match node.shape() {
        NodeShape::Null => "null".to_owned(),
        NodeShape::Boolean(flag) => flag.to_string(),
        NodeShape::Number(_) => "number".to_owned(),
        NodeShape::String(text) => format!("{text:?}"),
        NodeShape::Array(items) => format!("[{}]", items.into_iter().map(summary).collect::<Vec<_>>().join(",")),
        NodeShape::Object(members) => format!(
            "{{{}}}",
            members
                .into_iter()
                .map(|(name, value)| format!("{name}:{}", summary(value)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        NodeShape::Geometry(_) => "geometry".to_owned(),
    }
}

/// A walk, summarised as [`summary`] summarises a shape.
fn walked<'n, N: CompactNode<'n>>(node: N) -> String {
    match node.walk() {
        NodeShape::Null => "null".to_owned(),
        NodeShape::Boolean(flag) => flag.to_string(),
        NodeShape::Number(_) => "number".to_owned(),
        NodeShape::String(text) => format!("{text:?}"),
        NodeShape::Array(items) => format!("[{}]", items.map(walked).collect::<Vec<_>>().join(",")),
        NodeShape::Object(members) => format!(
            "{{{}}}",
            members.map(|(name, value)| format!("{name}:{}", walked(value))).collect::<Vec<_>>().join(",")
        ),
        NodeShape::Geometry(_) => "geometry".to_owned(),
    }
}

/// The upper bounds the walk of the object `node` gives for its members and
/// for the elements of its member `a`.
fn upper_bounds<'n, N: CompactNode<'n>>(node: N) -> (Option<usize>, Option<usize>) {
    let NodeShape::Object(members) = node.walk() else {
        panic!("an object");
    };
    let Some(NodeShape::Array(elements)) = node.member("a").map(CompactNode::walk) else {
        panic!("an array under a");
    };
    (members.size_hint().1, elements.size_hint().1)
}

/// Containers of a term [`DEEP`] does not use.
fn unused_container() -> ContainerTerms {
    let mut containers = ContainerTerms::none();
    containers.contain("z", TermContainer::Set);
    containers
}

/// Text is read in place, level by level, into the shape it is written as.
#[test]
fn text_is_read_into_the_shape_it_is_written_as() {
    let text = raw(&json!({"a": [1, "x\u{e9}", null, true, {"b": false}], "c": {"d": 2.5}}));
    let piece = JsonPiece::new(&text);
    pretty_assertions::assert_eq!(summary(piece), "{a:[number,\"x\u{e9}\",null,true,{b:false}],c:{d:number}}");
}

/// JSON-LD 1.1 section 4.6: a container reshapes only what is written under
/// its term, so every stack a reading assembles reads a document using no
/// such term as written, its walk handing up what its shape collects.
#[test]
fn every_stack_reads_a_document_four_levels_deep_as_written() {
    let text = written(DEEP);
    let piece = JsonPiece::new(&text);
    let budget = values();
    let bounded = BoundedPiece::new(piece, limit(1_000), &budget);
    let aliases = CoreTermAliases::keyword_spellings();
    let none = ContainerTerms::none();
    let unused = unused_container();
    let expected = [DEEP_SUMMARY.to_owned(), DEEP_SUMMARY.to_owned()];
    let read = |summaries: [String; 2], stack: &str| pretty_assertions::assert_eq!(summaries, expected, "{stack}");
    read([summary(piece), walked(piece)], "text");
    read([summary(bounded), walked(bounded)], "bounded");
    let core_terms = AliasedNode::new(bounded, aliases, ExpansionKeyTerms::core());
    read([summary(core_terms), walked(core_terms)], "aliased");
    let produced = ProducedNode::entity(core_terms);
    read([summary(produced), walked(produced)], "produced");
    let request = ProducedNode::entity(ContextReading::new(aliases, &none).read(bounded));
    read([summary(request), walked(request)], "request without containers");
    let contained = ProducedNode::entity(ContextReading::new(aliases, &unused).read(bounded));
    read([summary(contained), walked(contained)], "request with containers");
    let received = ContextReading::new(aliases, &unused).read(piece);
    read([summary(received), walked(received)], "received with containers");
}

/// Every stack without a `@nest` term bounds the children it hands up as the
/// node below it does, so the outermost shape reserves its one vector once
/// over a node that counts its children; text reads them as they are taken
/// and counts none.
#[test]
fn every_stack_without_nest_terms_bounds_the_children_as_the_node_below_does() {
    let text = written(DEEP);
    let piece = JsonPiece::new(&text);
    let budget = values();
    let bounded = BoundedPiece::new(piece, limit(1_000), &budget);
    let aliases = CoreTermAliases::keyword_spellings();
    let none = ContainerTerms::none();
    let unused = unused_container();
    let expected = (None, None);
    pretty_assertions::assert_eq!(upper_bounds(piece), expected, "text");
    pretty_assertions::assert_eq!(upper_bounds(bounded), expected, "bounded");
    let keys = ExpansionKeyTerms::core();
    pretty_assertions::assert_eq!(upper_bounds(AliasedNode::new(bounded, aliases, keys)), expected, "aliased");
    pretty_assertions::assert_eq!(
        upper_bounds(ProducedNode::entity(AliasedNode::new(bounded, aliases, keys))),
        expected,
        "produced"
    );
    pretty_assertions::assert_eq!(
        upper_bounds(ProducedNode::entity(ContextReading::new(aliases, &none).read(bounded))),
        expected,
        "request without containers"
    );
    pretty_assertions::assert_eq!(
        upper_bounds(ProducedNode::entity(ContextReading::new(aliases, &unused).read(bounded))),
        expected,
        "request with containers"
    );
}

/// A `@nest` alias leaves the count of members unbounded, so every stack over
/// the container layer reserves room for the members the node below reserves,
/// none for text, which counts none.
#[test]
fn every_stack_under_a_nest_term_reserves_what_the_node_below_reserves() {
    let text = written(DEEP);
    let piece = JsonPiece::new(&text);
    let budget = values();
    let bounded = BoundedPiece::new(piece, limit(1_000), &budget);
    let aliases = CoreTermAliases::keyword_spellings();
    let mut nest = ContainerTerms::none();
    nest.contain("n", TermContainer::Nest);
    let reading = ContextReading::new(aliases, &nest);
    let NodeShape::Object(received) = reading.read(piece).walk() else {
        panic!("an object");
    };
    pretty_assertions::assert_eq!((received.size_hint(), received.reservation()), ((0, None), 0));
    let NodeShape::Object(request) = ProducedNode::entity(reading.read(bounded)).walk() else {
        panic!("an object");
    };
    pretty_assertions::assert_eq!((request.size_hint(), request.reservation()), ((0, None), 0));
}

/// A member written twice counts as written last, as a parsed tree keeps it.
#[test]
fn a_member_written_twice_is_read_as_written_last() {
    let text = written(r#"{"a": 1, "a": "last"}"#);
    let piece = JsonPiece::new(&text);
    pretty_assertions::assert_eq!(CompactNode::member(piece, "a").and_then(CompactNode::text).as_deref(), Some("last"));
    let budget = values();
    let request = ProducedNode::entity(ContextReading::keyword_spellings().read(BoundedPiece::new(piece, limit(1_000), &budget)));
    pretty_assertions::assert_eq!(request.member("a").and_then(CompactNode::text).as_deref(), Some("last"));
}

/// Clause 5.5.7 and JSON-LD 1.1 API section 6.2.2: a member name and a
/// `type` value written under an alias are read as the core term, at any
/// depth; any other value is never renamed.
#[test]
fn names_and_type_strings_are_read_as_core_terms_at_every_depth() {
    let mut aliases = CoreTermAliases::none();
    aliases.alias("kind", "type");
    aliases.alias("Prop", "Property");
    let text = written(r#"{"kind": "Prop", "a": {"kind": ["Prop", "x"], "b": [{"kind": "Prop", "v": "Prop"}]}}"#);
    pretty_assertions::assert_eq!(
        summary(AliasedNode::new(JsonPiece::new(&text), &aliases, ExpansionKeyTerms::core())),
        r#"{type:"Property",a:{type:["Property","x"],b:[{type:"Property",v:"Prop"}]}}"#
    );
}

/// Clause 5.2.2 has implementations ignore the system times a producer
/// supplies, and clause 5.2.5 makes `previousValue` read-only, at every
/// depth; a Temporal Evolution keeps the `deletedAt` of a deleted instance
/// (clauses 4.5.7 and 5.5.4).
#[test]
fn broker_generated_members_are_dropped_at_every_depth() {
    let text = written(r#"{"createdAt": 1, "a": {"modifiedAt": 2, "b": [{"deletedAt": 3, "previousValue": 4, "c": 5}]}}"#);
    let piece = JsonPiece::new(&text);
    pretty_assertions::assert_eq!(summary(ProducedNode::entity(piece)), "{a:{b:[{c:number}]}}");
    pretty_assertions::assert_eq!(summary(ProducedNode::evolution(piece)), "{a:{b:[{deletedAt:number,c:number}]}}");
}

/// Clause 5.2.5 gives an attribute instance its `previousValue`; on an entity
/// the name is that of an attribute, which is read for the write to be refused
/// (clause 4.5.1). A bare Attribute Fragment is an instance.
#[test]
fn a_previous_member_is_dropped_from_an_instance_and_read_on_an_entity() {
    let text = written(r#"{"previousValue": {"previousValue": 1, "value": 2}, "previousObject": [{"previousObject": 3}]}"#);
    let piece = JsonPiece::new(&text);
    let on_an_entity = "{previousValue:{value:number},previousObject:[{}]}";
    pretty_assertions::assert_eq!(summary(ProducedNode::entity(piece)), on_an_entity);
    pretty_assertions::assert_eq!(summary(ProducedNode::evolution(piece)), on_an_entity);
    pretty_assertions::assert_eq!(summary(ProducedNode::fragment(piece)), "{}");
}

/// A value of request text is admitted as a literal of its own, with the
/// canonical spelling of its numbers.
#[test]
fn a_value_of_request_text_is_admitted_as_a_literal() {
    let text = written(r#"{"v": {"n": 1.50}}"#);
    let piece = JsonPiece::new(&text);
    let literal = CompactNode::member(piece, "v").expect("the member").literal().expect("admitted");
    pretty_assertions::assert_eq!(literal, JsonLiteral::admit(r#"{"n":1.5}"#).expect("a literal"));
    pretty_assertions::assert_eq!(literal.text(), r#"{"n":1.5}"#);
}

/// A string node decodes through the string.
#[test]
fn a_string_node_decodes_as_the_type_it_names() {
    let text = raw(&json!({"id": "urn:ngsi-ld:T:1", "bad": "not a uri"}));
    let piece = JsonPiece::new(&text);
    for (member, decodes) in [("id", true), ("bad", false)] {
        let from_text = CompactNode::member(piece, member).expect("the member").decoded::<Identifier>();
        pretty_assertions::assert_eq!(from_text.is_ok(), decodes, "{member}");
    }
}

/// A geometry is read from the slice of text it is.
#[test]
fn a_geometry_is_read_from_its_text() {
    let text = raw(&json!({"value": {"type": "Point", "coordinates": [1.0, 2.0]}}));
    let piece = JsonPiece::new(&text);
    let written = CompactNode::member(piece, "value").expect("the member").read_geometry();
    assert!(written.is_ok(), "{written:?}");
}

/// Whether `value`, written under the term `owner` in place of a whole
/// attribute member, is the NGSI-LD Null.
fn is_member_null(value: &Value) -> bool {
    let text = raw(value);
    let member = JsonPiece::new(&text);
    is_member_ngsi_ld_null(member, &reading_shape(member), "owner")
}

/// Clause 4.5.0 with JSON-LD 1.1 expansion: an array of one element expands
/// as the element, a node reference to the Null is the Null, and so is a value
/// object holding it (JSON-LD 1.1 API section 6.3.2), so every such spelling
/// of a whole member is the Null.
#[test]
fn every_spelling_expanding_to_the_null_is_a_member_null() {
    for spelling in [
        json!("urn:ngsi-ld:null"),
        json!(["urn:ngsi-ld:null"]),
        json!({"@id": "urn:ngsi-ld:null"}),
        json!({"id": "urn:ngsi-ld:null"}),
        json!([{"@id": "urn:ngsi-ld:null"}]),
        json!({"@value": "urn:ngsi-ld:null"}),
        json!({"@language": "fr", "@value": "urn:ngsi-ld:null", "@direction": "rtl"}),
        json!([{"@value": "urn:ngsi-ld:null"}]),
    ] {
        assert!(is_member_null(&spelling), "{spelling}");
    }
}

/// The Null beside anything else, or under any other member, is no member
/// Null: an object naming more than its `@id` is a node, a value object
/// holding another member is no value object of a string, and an array of two
/// elements is two values.
#[test]
fn the_null_beside_other_data_is_no_member_null() {
    for spelling in [
        json!(["urn:ngsi-ld:null", "urn:ngsi-ld:null"]),
        json!({"@id": "urn:ngsi-ld:null", "type": "Thing"}),
        json!({"@id": "urn:ngsi-ld:null", "@value": "urn:ngsi-ld:null"}),
        json!({"@value": "urn:ngsi-ld:null", "@id": "urn:ngsi-ld:null"}),
        json!({"@value": "urn:ngsi-ld:null", "type": "Property"}),
        json!({"type": "Property", "@value": "urn:ngsi-ld:null"}),
        json!({"@value": "urn:ngsi-ld:null", "@language": 5}),
        json!({"@language": "fr"}),
        json!({"value": "urn:ngsi-ld:null"}),
        json!({"object": "urn:ngsi-ld:null"}),
        json!([["urn:ngsi-ld:null"]]),
        json!("https://uri.etsi.org/ngsi-ld/null"),
        json!(null),
        json!([]),
        json!({}),
    ] {
        assert!(!is_member_null(&spelling), "{spelling}");
    }
}

/// JSON-LD 1.1 API, Expansion Algorithm step 13.6: under a term typed `@json`
/// the member is one JSON literal, which is the Null as the string itself
/// alone; every other spelling is a JSON object or array, and data.
#[test]
fn under_a_term_typed_json_only_the_bare_string_is_a_member_null() {
    let mut keys = ExpansionKeyTerms::core().clone();
    keys.record("settings", TermReading::Literal);
    let reading = ContextReading::keyword_spellings().with_key_terms(&keys);
    let member_null = |value: &Value, term: &str| {
        let text = raw(value);
        let member = reading.read(JsonPiece::new(&text));
        is_member_ngsi_ld_null(member, &reading_shape(member), term)
    };
    assert!(member_null(&json!("urn:ngsi-ld:null"), "settings"));
    for spelling in [
        json!({"@value": "urn:ngsi-ld:null"}),
        json!([{"@value": "urn:ngsi-ld:null"}]),
        json!(["urn:ngsi-ld:null"]),
        json!({"@id": "urn:ngsi-ld:null"}),
    ] {
        assert!(!member_null(&spelling, "settings"), "{spelling}");
        assert!(member_null(&spelling, "owner"), "{spelling}");
    }
}
