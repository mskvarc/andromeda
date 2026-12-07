//! The allocations of one `shape()` of an object read through each stack of
//! layers the broker assembles: the text alone, the bounded text, the reading
//! of a peer's entity (the context's layers over the text) and the reading of
//! a request (members the broker generates dropped over the context's layers
//! over the bounded text), and the four layers stacked by hand.
//!
//! Every layer hands the children of the layer below up as they are taken, so
//! the text reader's vector of members (whose growth is counted, five
//! allocations for 50 members and six for 100) is followed by the one vector
//! the outermost `shape()` collects, reserved once, whatever the depth of the
//! stack and whatever containers the context gives its terms. A member under a
//! container term is walked only when it is the array or the object its
//! container reshapes, which adds the text reader's vector of its children:
//! the members of an object under a `@nest` alias (and one growth of the
//! collected vector when the members lifted out outnumber the members
//! written, and the heap for the enclosing objects of a third nested level),
//! the elements of an array under a `@set` term, the members of an object
//! under a map term. A member of any other kind under those terms adds
//! nothing. The text alone and the bounded text undo no container, so their
//! counts are those of the flat object.
//!
//! `serde_json` checks the text of every raw value it hands over, keeping the
//! containers enclosing the one it reads on a stack it allocates once a
//! container opens inside another: a member whose value nests a container adds
//! that allocation each time its text is read as a value of its own.
//!
//! The counts are those of the second `shape()`; the measurement counts the
//! allocations of the calling thread alone, so the other tests of the binary
//! do not disturb it. A change that moves a count updates its pinned figure in
//! the same change.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_json_literal::piece::JsonPiece;
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_representation::{
    compact_node::{
        CompactNode,
        aliased_node::AliasedNode,
        bounded_piece::BoundedPiece,
        contained_node::ContainedNode,
        context_reading::ContextReading,
        produced_node::ProducedNode,
    },
    container_terms::{ContainerTerms, TermContainer},
    core_term_aliases::CoreTermAliases,
    expansion_key_terms::ExpansionKeyTerms,
    value_budget::ValueBudget,
};
use serde_json::value::RawValue;
use std::{fmt::Write, num::NonZeroUsize};

/// Allocations of the text, the bounded text, a peer's entity, a request and
/// the four layers by hand, for an object of 50 and of 100 members under a
/// context that gives a term a container or none.
const OBJECT_ALLOCATIONS: [[u64; 5]; 2] = [[5, 6, 6, 6, 6], [6, 7, 7, 7, 7]];

/// The same, for the object of 50 and of 100 members one of which, under a
/// `@nest` alias, holds an object holding a member and a second `@nest`
/// object of one member: in every stack the check of the `@nest` member's
/// text, which nests the second object, and where the context nests, the two
/// nested objects' own members and one growth of the collected vector.
const NESTED_OBJECT_ALLOCATIONS: [[u64; 5]; 2] = [[7, 8, 11, 11, 11], [8, 9, 12, 12, 12]];

/// The same, with a third `@nest` object inside the second: its members, the
/// stack in which the text reader of the second object keeps the levels of
/// the value it passes over two deep, the enclosing objects' members still to
/// be read moved to the heap once a third level encloses it, and where the
/// context nests, the check of the second object's text, which nests the
/// third.
const THRICE_NESTED_OBJECT_ALLOCATIONS: [[u64; 5]; 2] = [[7, 8, 15, 15, 15], [8, 9, 16, 16, 16]];

/// The same, for a member under a `@set` term holding an array of one and of
/// two elements: the array's elements, read to tell an array of one, whose
/// element is taken, from an array of several, handed up as written.
const SET_MEMBER_ALLOCATIONS: [[[u64; 5]; 2]; 2] = [[[5, 6, 7, 7, 7], [6, 7, 8, 8, 8]], [[5, 6, 7, 7, 7], [6, 7, 8, 8, 8]]];

/// The same, for a member under a map term holding an object of one and of
/// two keys: the object's members, read to tell a map of one, whose value is
/// taken, from a map of several, handed up as the array of its values.
const MAP_MEMBER_ALLOCATIONS: [[[u64; 5]; 2]; 2] = [[[5, 6, 7, 7, 7], [6, 7, 8, 8, 8]], [[5, 6, 7, 7, 7], [6, 7, 8, 8, 8]]];

/// The member an object writes eleventh, in place of `m10`.
#[derive(Clone, Copy)]
enum Written {
    /// `m10` itself: every member is written in the object itself.
    Flat,
    /// `"n": {"x": 1, "n": {"y": 2}}`, two `@nest` objects, one inside the
    /// other.
    NestedTwice,
    /// `"n": {"x": 1, "n": {"y": 2, "n": {"z": 3}}}`, three `@nest` objects.
    NestedThrice,
    /// `"tps": ["a"]`, an array of one under a `@set` term.
    SetOfOne,
    /// `"tps": ["a", "b"]`, an array of two under a `@set` term.
    SetOfTwo,
    /// `"idx": {"k": 1}`, an object of one key under a map term.
    MapOfOne,
    /// `"idx": {"k": 1, "l": 2}`, an object of two keys under a map term.
    MapOfTwo,
    /// `"tps": {"type": "Property", "value": 1}`, an object under a `@set`
    /// term.
    SetOfObject,
    /// `"n": [1, 2]`, an array under a `@nest` alias.
    NestOfArray,
    /// `"idx": [1, 2]`, an array under a map term.
    MapOfArray,
}

impl Written {
    /// The text of the member, when it is not `m10`.
    const fn text(self) -> Option<&'static str> {
        match self {
            Written::Flat => None,
            Written::NestedTwice => Some(r#""n": {"x": 1, "n": {"y": 2}}"#),
            Written::NestedThrice => Some(r#""n": {"x": 1, "n": {"y": 2, "n": {"z": 3}}}"#),
            Written::SetOfOne => Some(r#""tps": ["a"]"#),
            Written::SetOfTwo => Some(r#""tps": ["a", "b"]"#),
            Written::MapOfOne => Some(r#""idx": {"k": 1}"#),
            Written::MapOfTwo => Some(r#""idx": {"k": 1, "l": 2}"#),
            Written::SetOfObject => Some(r#""tps": {"type": "Property", "value": 1}"#),
            Written::NestOfArray => Some(r#""n": [1, 2]"#),
            Written::MapOfArray => Some(r#""idx": [1, 2]"#),
        }
    }
}

/// An object of `members` members, the eleventh as `written` writes it.
fn object(members: usize, written: Written) -> Box<RawValue> {
    let mut text = String::from("{");
    for member in 0..members {
        if member > 0 {
            text.push(',');
        }
        match written.text() {
            Some(eleventh) if member == 10 => text.push_str(eleventh),
            Some(_) | None => write!(text, r#""m{member}": {member}"#).expect("a string is written"),
        }
    }
    text.push('}');
    RawValue::from_string(text).expect("the object is JSON")
}

/// The allocations of the second `shape()` of `node`.
fn counted<'n, N: CompactNode<'n>>(node: N) -> u64 {
    drop(node.shape());
    allocation_counter::measure(|| drop(node.shape())).count_total
}

/// The allocations of one `shape()` of `text` through each stack, read under
/// `containers`.
fn stack_counts(text: &RawValue, containers: &ContainerTerms) -> [u64; 5] {
    let aliases = CoreTermAliases::keyword_spellings();
    let reading = ContextReading::new(aliases, containers);
    let values = ValueBudget::new(JsonValueLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit")));
    let positions = GeometryPositionLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit"));
    let piece = JsonPiece::new(text);
    let bounded = BoundedPiece::new(piece, positions, &values);
    [
        counted(piece),
        counted(bounded),
        counted(reading.read(piece)),
        counted(ProducedNode::new(reading.read(bounded))),
        counted(ProducedNode::new(AliasedNode::new(
            ContainedNode::new(bounded, containers),
            aliases,
            ExpansionKeyTerms::core(),
        ))),
    ]
}

/// The counts of each stack for the objects of 50 and of 100 members, the
/// eleventh as `written` writes it, read under `containers`.
fn counts(written: Written, containers: &ContainerTerms) -> [[u64; 5]; 2] {
    [50, 100].map(|members| stack_counts(&object(members, written), containers))
}

/// The containers a context without any, one with a `@set` term, one with a
/// `@nest` alias and one with an `@index` map give.
fn contexts() -> [ContainerTerms; 4] {
    let mut set = ContainerTerms::none();
    set.contain("tps", TermContainer::Set);
    let mut nest = ContainerTerms::none();
    nest.contain("n", TermContainer::Nest);
    let mut map = ContainerTerms::none();
    map.contain("idx", TermContainer::Map);
    [ContainerTerms::none(), set, nest, map]
}

#[test]
fn every_stack_collects_one_vector_beyond_the_text_reader_under_every_context() {
    for containers in contexts() {
        assert_eq!(counts(Written::Flat, &containers), OBJECT_ALLOCATIONS, "{containers:?}");
    }
}

#[test]
fn a_member_its_container_does_not_reshape_is_not_walked() {
    let [_, set, nest, map] = contexts();
    for (written, containers) in [(Written::SetOfObject, &set), (Written::NestOfArray, &nest), (Written::MapOfArray, &map)] {
        assert_eq!(counts(written, containers), OBJECT_ALLOCATIONS, "{containers:?}");
    }
}

#[test]
fn a_nest_alias_holding_objects_adds_their_members_and_one_growth() {
    let [_, _, nest, _] = contexts();
    assert_eq!(counts(Written::NestedTwice, &nest), NESTED_OBJECT_ALLOCATIONS);
}

#[test]
fn a_nest_object_inside_a_third_enclosing_one_moves_the_enclosing_members_to_the_heap() {
    let [_, _, nest, _] = contexts();
    assert_eq!(counts(Written::NestedThrice, &nest), THRICE_NESTED_OBJECT_ALLOCATIONS);
}

#[test]
fn a_set_term_holding_an_array_adds_its_elements_once() {
    let [_, set, _, _] = contexts();
    assert_eq!(
        [Written::SetOfOne, Written::SetOfTwo].map(|written| counts(written, &set)),
        SET_MEMBER_ALLOCATIONS
    );
}

#[test]
fn a_map_term_holding_an_object_adds_its_members_once() {
    let [_, _, _, map] = contexts();
    assert_eq!(
        [Written::MapOfOne, Written::MapOfTwo].map(|written| counts(written, &map)),
        MAP_MEMBER_ALLOCATIONS
    );
}
