//! A compact node whose members are read as compaction writes them without
//! the containers of the terms they are written under.
//!
//! [`ContainerTerms`] says which terms a context reshapes. Under a `@set` term
//! an array of one is read as its one value; under a map container an object
//! holding one key is read as the value under it, the key being an index, an
//! identifier or a type the value states again; a map of several keys is read
//! as the array of its values in written order, the elements of a value that
//! is an array taking its place, which is what JSON-LD 1.1 expansion makes of
//! the map; the members under a `@nest` alias are read as members of the
//! object holding it. A value is never reshaped inside: what a node holds as
//! JSON is taken from the node as it was written.
//!
//! Each member is read as it is taken from the node below: the members under a
//! `@nest` alias are handed up in its place, and the values of a map of
//! several keys in place of the map, so the layer's walk is a flat map over
//! the walk below it.

use crate::{
    compact_node::{CompactNode, NodeKind, NodeShape, WalkedChildren, compact_member_name::CompactMemberName, context_reading::ContextReading, only},
    container_terms::{ContainerTerms, TermContainer},
    expansion_key_terms::ExpansionKeyTerms,
    value_budget::ValueBudget,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, uri::Uri};
use serde::de::DeserializeSeed;
use smallvec::SmallVec;
use std::mem;

/// How many objects enclosing a `@nest` object a reading holds in place
/// before it allocates for them.
const ENCLOSING_IN_PLACE: usize = 2;

/// What a node is read as.
#[derive(Debug, Clone, Copy)]
enum Reading {
    /// The node as it was written.
    AsWritten,
    /// The object of a map container with several keys, read as the array of
    /// its values.
    MapValues,
}

/// A compact node whose members are read without the containers of their
/// terms.
#[derive(Debug, Clone, Copy)]
pub struct ContainedNode<'a, N> {
    /// The node as written.
    node: N,
    /// The terms whose container reshapes what is compacted under them.
    containers: &'a ContainerTerms,
    /// What the node is read as.
    reading: Reading,
}

impl<'a, N> ContainedNode<'a, N> {
    /// Read `node` without the containers `containers` records.
    #[must_use]
    pub const fn new(node: N, containers: &'a ContainerTerms) -> ContainedNode<'a, N> {
        ContainedNode {
            node,
            containers,
            reading: Reading::AsWritten,
        }
    }

    /// `node`, the object of a map container, read as the array of its values.
    const fn map_values(node: N, containers: &'a ContainerTerms) -> ContainedNode<'a, N> {
        ContainedNode {
            node,
            containers,
            reading: Reading::MapValues,
        }
    }
}

/// The elements of `node`, walked only when its kind says it is an array.
fn elements_of<'n, N: CompactNode<'n>>(node: N) -> Option<N::Elements> {
    match node.node_kind() {
        NodeKind::Array => match node.walk() {
            NodeShape::Array(items) => Some(items),
            NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => None,
        },
        NodeKind::Leaf | NodeKind::Object => None,
    }
}

/// The members of `node`, walked only when its kind says it is an object.
fn members_of<'n, N: CompactNode<'n>>(node: N) -> Option<N::Members> {
    match node.node_kind() {
        NodeKind::Object => match node.walk() {
            NodeShape::Object(members) => Some(members),
            NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_) => None,
        },
        NodeKind::Leaf | NodeKind::Array => None,
    }
}

/// The node of a member under a map container: the value under the one key of
/// a map of one, the values of a map of several, and any other node as
/// written.
fn map_member<'a, 'n, N: CompactNode<'n>>(node: N, containers: &'a ContainerTerms) -> ContainedNode<'a, N> {
    match members_of(node) {
        Some(mut members) => match (members.next(), members.next()) {
            (Some((_, value)), None) => ContainedNode::new(value, containers),
            (Some(_), Some(_)) => ContainedNode::map_values(node, containers),
            (None, Some(_) | None) => ContainedNode::new(node, containers),
        },
        None => ContainedNode::new(node, containers),
    }
}

/// The one element of the array `node` is, when it holds exactly one.
fn single_element<'n, N: CompactNode<'n>>(node: N) -> Option<N> {
    elements_of(node).and_then(only)
}

/// Where the elements a contained array hands up come from.
enum ElementSource<'n, N: CompactNode<'n>> {
    /// The elements of an array as written.
    Written(N::Elements),
    /// The values of a map of several keys, in written order, the elements of
    /// a value that is an array taking its place.
    MapValues {
        /// The keys of the map and the values under them, still to be read.
        values: N::Members,
        /// The elements still to be read of the array value being read.
        elements: Option<N::Elements>,
    },
}

impl<'n, N: CompactNode<'n>> ElementSource<'n, N> {
    /// The next element, as written.
    fn next(&mut self) -> Option<N> {
        match self {
            ElementSource::Written(items) => items.next(),
            ElementSource::MapValues { values, elements } => loop {
                if let Some(element) = elements.as_mut().and_then(Iterator::next) {
                    return Some(element);
                }
                let (_, value) = values.next()?;
                *elements = elements_of(value);
                if elements.is_none() {
                    return Some(value);
                }
            },
        }
    }
}

/// The elements of a contained array, or the values of a map of several keys
/// read as one, each read without the containers of its terms.
pub struct ContainedElements<'a, 'n, N: CompactNode<'n>> {
    /// Where the elements come from.
    source: ElementSource<'n, N>,
    /// The terms whose container reshapes what is compacted under them.
    containers: &'a ContainerTerms,
}

impl<'a, 'n, N: CompactNode<'n>> Iterator for ContainedElements<'a, 'n, N> {
    type Item = ContainedNode<'a, N>;

    fn next(&mut self) -> Option<ContainedNode<'a, N>> {
        self.source.next().map(|node| ContainedNode::new(node, self.containers))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.source {
            ElementSource::Written(items) => items.size_hint(),
            ElementSource::MapValues { .. } => (0, None),
        }
    }
}

impl<'n, N: CompactNode<'n>> WalkedChildren for ContainedElements<'_, 'n, N> {
    fn reservation(&self) -> usize {
        // A map's values stand one for each key unless a value is an array.
        match &self.source {
            ElementSource::Written(items) => items.reservation(),
            ElementSource::MapValues { values, elements } => values.reservation() + elements.as_ref().map_or(0, WalkedChildren::reservation),
        }
    }
}

/// The members of a contained object, those under a `@nest` alias read as its
/// own, each read without the container of its term.
pub struct ContainedMembers<'a, 'n, N: CompactNode<'n>> {
    /// The members still to be read of the object being read: the node's own,
    /// or those of the innermost `@nest` object whose members are lifted.
    members: N::Members,
    /// The members still to be read of each object enclosing a `@nest` object
    /// being lifted, the innermost last. Two levels are held in place, so only
    /// a `@nest` object nested in a third enclosing one allocates.
    enclosing: SmallVec<[N::Members; ENCLOSING_IN_PLACE]>,
    /// The terms whose container reshapes what is compacted under them.
    containers: &'a ContainerTerms,
}

impl<'a, 'n, N: CompactNode<'n>> Iterator for ContainedMembers<'a, 'n, N> {
    type Item = (CompactMemberName<'n>, ContainedNode<'a, N>);

    fn next(&mut self) -> Option<(CompactMemberName<'n>, ContainedNode<'a, N>)> {
        loop {
            let Some((name, node)) = self.members.next() else {
                self.members = self.enclosing.pop()?;
                continue;
            };
            let read = match self.containers.container_of(&name) {
                Some(TermContainer::Nest) => match members_of(node) {
                    Some(nested) => {
                        self.enclosing.push(mem::replace(&mut self.members, nested));
                        continue;
                    }
                    None => ContainedNode::new(node, self.containers),
                },
                Some(TermContainer::Set) => ContainedNode::new(single_element(node).unwrap_or(node), self.containers),
                Some(TermContainer::Map) => map_member(node, self.containers),
                None => ContainedNode::new(node, self.containers),
            };
            return Some((name, read));
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        // A member under a `@nest` alias stands for any number of members, so
        // only a context without one keeps the count of the node below.
        if self.containers.nests() { (0, None) } else { self.members.size_hint() }
    }
}

impl<'n, N: CompactNode<'n>> WalkedChildren for ContainedMembers<'_, 'n, N> {
    fn reservation(&self) -> usize {
        self.members.reservation() + self.enclosing.iter().map(WalkedChildren::reservation).sum::<usize>()
    }
}

impl<'a: 'n, 'n, N: CompactNode<'n>> CompactNode<'n> for ContainedNode<'a, N> {
    type Elements = ContainedElements<'a, 'n, N>;
    type Members = ContainedMembers<'a, 'n, N>;

    fn walk(self) -> NodeShape<'n, ContainedElements<'a, 'n, N>, ContainedMembers<'a, 'n, N>> {
        let containers = self.containers;
        let members = |members| ContainedMembers {
            members,
            enclosing: SmallVec::new(),
            containers,
        };
        match self.node.walk() {
            NodeShape::Object(written) => match self.reading {
                Reading::MapValues => NodeShape::Array(ContainedElements {
                    source: ElementSource::MapValues {
                        values: written,
                        elements: None,
                    },
                    containers,
                }),
                Reading::AsWritten => NodeShape::Object(members(written)),
            },
            shape @ (NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_)) => {
                shape.map_children(
                    |items| ContainedElements {
                        source: ElementSource::Written(items),
                        containers,
                    },
                    members,
                )
            }
        }
    }

    fn literal(self) -> Result<JsonLiteral, JsonLiteralError> {
        self.node.literal()
    }

    fn decoded_by<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S) -> Result<T, serde_json::Error> {
        self.node.decoded_by(seed)
    }

    fn is_null(self) -> bool {
        self.node.is_null()
    }

    fn node_kind(self) -> NodeKind {
        match (self.node.node_kind(), self.reading) {
            (NodeKind::Object, Reading::MapValues) => NodeKind::Array,
            (kind, Reading::AsWritten | Reading::MapValues) => kind,
        }
    }

    fn value_budget(self) -> Option<&'n ValueBudget> {
        self.node.value_budget()
    }

    fn stored_uri(self) -> Option<&'n Uri> {
        self.node.stored_uri()
    }

    fn checked_type_name(self) -> Option<&'n EntityTypeName> {
        self.node.checked_type_name()
    }

    fn checked_type_names(self) -> Option<Vec<EntityTypeName>> {
        self.node.checked_type_names()
    }

    fn decoded_through<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S, reading: ContextReading<'_>) -> Result<T, serde_json::Error> {
        self.node.decoded_through(seed, reading.with_containers(self.containers))
    }

    fn geometry_limit(self) -> Option<GeometryPositionLimit> {
        self.node.geometry_limit()
    }

    fn redefines_core_terms(self) -> bool {
        self.node.redefines_core_terms()
    }

    fn key_terms(self) -> &'n ExpansionKeyTerms {
        self.node.key_terms()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        compact_node::{CompactNode, NodeKind, NodeShape, contained_node::ContainedNode},
        container_terms::{ContainerTerms, TermContainer},
    };
    use andromeda_json_literal::piece::JsonPiece;
    use serde_json::value::RawValue;

    /// The containers a `@set` type alias, an `@index` map and a `@nest`
    /// alias give.
    fn containers() -> ContainerTerms {
        let mut containers = ContainerTerms::none();
        containers.contain("tps", TermContainer::Set);
        containers.contain("speed", TermContainer::Map);
        containers.contain("n", TermContainer::Nest);
        containers
    }

    /// The names of the members of `node` and whether each is a string.
    fn member_kinds<'n, N: CompactNode<'n>>(node: N) -> Vec<(String, &'static str)> {
        let NodeShape::Object(members) = node.shape() else {
            panic!("an object");
        };
        members
            .into_iter()
            .map(|(name, value)| {
                let kind = match value.shape() {
                    NodeShape::String(_) => "string",
                    NodeShape::Array(_) => "array",
                    NodeShape::Object(_) => "object",
                    NodeShape::Number(_) => "number",
                    NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Geometry(_) => "scalar",
                };
                (name.into_text().into_owned(), kind)
            })
            .collect()
    }

    /// The kinds `member_kinds` gives, owned.
    fn kinds(expected: &[(&str, &'static str)]) -> Vec<(String, &'static str)> {
        expected.iter().map(|(name, kind)| ((*name).to_owned(), *kind)).collect()
    }

    #[test]
    fn an_array_of_one_under_a_set_term_is_its_value() {
        let text = RawValue::from_string(r#"{"tps": ["Property"], "other": ["x"]}"#.to_owned()).expect("JSON");
        let containers = containers();
        let node = ContainedNode::new(JsonPiece::new(&text), &containers);
        pretty_assertions::assert_eq!(member_kinds(node), kinds(&[("tps", "string"), ("other", "array")]));
    }

    #[test]
    fn a_set_term_holding_several_values_is_read_as_written() {
        let text = RawValue::from_string(r#"{"tps": ["a", "b"]}"#.to_owned()).expect("JSON");
        let containers = containers();
        let node = ContainedNode::new(JsonPiece::new(&text), &containers);
        pretty_assertions::assert_eq!(member_kinds(node), kinds(&[("tps", "array")]));
    }

    #[test]
    fn a_map_of_one_key_is_the_value_under_it() {
        let text = RawValue::from_string(r#"{"speed": {"@none": {"type": "Property", "value": 50}}}"#.to_owned()).expect("JSON");
        let containers = containers();
        let node = ContainedNode::new(JsonPiece::new(&text), &containers);
        let speed = node.member("speed").expect("the member");
        pretty_assertions::assert_eq!(speed.member("value").map(|value| matches!(value.shape(), NodeShape::Number(_))), Some(true));
    }

    #[test]
    fn a_map_of_no_key_is_read_as_written() {
        let text = RawValue::from_string(r#"{"speed": {}}"#.to_owned()).expect("JSON");
        let containers = containers();
        let node = ContainedNode::new(JsonPiece::new(&text), &containers);
        let speed = node.member("speed").expect("the member");
        assert!(matches!(speed.shape(), NodeShape::Object(members) if members.is_empty()));
    }

    #[test]
    fn the_members_under_a_nest_alias_belong_to_its_object() {
        let text = RawValue::from_string(r#"{"id": "urn:x", "n": {"brand": "a", "n": {"model": "b"}}}"#.to_owned()).expect("JSON");
        let containers = containers();
        let node = ContainedNode::new(JsonPiece::new(&text), &containers);
        pretty_assertions::assert_eq!(member_kinds(node), kinds(&[("id", "string"), ("brand", "string"), ("model", "string")]));
    }

    /// JSON-LD 1.1 section 4.4.1: the values of nested properties are read as
    /// if written in the node holding the `@nest` alias, at any depth.
    #[test]
    fn members_under_nested_nest_aliases_are_lifted_in_written_order() {
        let text = RawValue::from_string(r#"{"a": 1, "n": {"b": 2, "n": {"c": 3, "n": {"d": 4}}}, "e": 5}"#.to_owned()).expect("JSON");
        let containers = containers();
        let node = ContainedNode::new(JsonPiece::new(&text), &containers);
        pretty_assertions::assert_eq!(
            member_kinds(node),
            kinds(&[("a", "number"), ("b", "number"), ("c", "number"), ("d", "number"), ("e", "number")])
        );
    }

    #[test]
    fn a_nest_alias_holding_no_object_is_read_as_written() {
        let text = RawValue::from_string(r#"{"n": 5, "m": [1]}"#.to_owned()).expect("JSON");
        let containers = containers();
        let node = ContainedNode::new(JsonPiece::new(&text), &containers);
        pretty_assertions::assert_eq!(member_kinds(node), kinds(&[("n", "number"), ("m", "array")]));
    }

    /// The numbers the elements of the array `node` is hold, in order.
    fn numbers<'n, N: CompactNode<'n>>(node: N) -> Vec<String> {
        let NodeShape::Array(items) = node.shape() else {
            panic!("an array");
        };
        items
            .into_iter()
            .map(|item| match item.shape() {
                NodeShape::Number(text) => text.into_owned(),
                NodeShape::Array(inner) => format!("[{}]", numbers_of(inner).join(",")),
                NodeShape::Null | NodeShape::Boolean(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => {
                    panic!("a number")
                }
            })
            .collect()
    }

    /// The numbers `items` hold, in order.
    fn numbers_of<'n, N: CompactNode<'n>>(items: Vec<N>) -> Vec<String> {
        items
            .into_iter()
            .map(|item| match item.shape() {
                NodeShape::Number(text) => text.into_owned(),
                NodeShape::Null | NodeShape::Boolean(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => {
                    panic!("a number")
                }
            })
            .collect()
    }

    #[test]
    fn a_map_of_two_keys_is_the_array_of_its_values_in_written_order() {
        let text = RawValue::from_string(r#"{"speed": {"b": 1, "a": 2}}"#.to_owned()).expect("JSON");
        let containers = containers();
        let node = ContainedNode::new(JsonPiece::new(&text), &containers);
        pretty_assertions::assert_eq!(numbers(node.member("speed").expect("the member")), vec!["1".to_owned(), "2".to_owned()]);
    }

    #[test]
    fn a_map_key_holding_an_array_gives_its_elements_their_places() {
        let text = RawValue::from_string(r#"{"speed": {"a": [1, 2], "b": 3, "c": [4]}}"#.to_owned()).expect("JSON");
        let containers = containers();
        let node = ContainedNode::new(JsonPiece::new(&text), &containers);
        pretty_assertions::assert_eq!(
            numbers(node.member("speed").expect("the member")),
            vec!["1".to_owned(), "2".to_owned(), "3".to_owned(), "4".to_owned()]
        );
    }

    /// JSON-LD 1.1 expansion of a map: the array under a key holds the values
    /// of that key, and an array among them is a value of its own.
    #[test]
    fn a_map_key_holding_nested_arrays_flattens_one_level() {
        let text = RawValue::from_string(r#"{"speed": {"a": [[1, 2]], "b": 3}}"#.to_owned()).expect("JSON");
        let containers = containers();
        let node = ContainedNode::new(JsonPiece::new(&text), &containers);
        pretty_assertions::assert_eq!(numbers(node.member("speed").expect("the member")), vec!["[1,2]".to_owned(), "3".to_owned()]);
    }

    /// The kind of a member is the kind it is read as: a map of several keys
    /// is read as the array of its values.
    #[test]
    fn a_member_has_the_kind_it_is_read_as() {
        let text = RawValue::from_string(r#"{"speed": {"a": 1, "b": 2}, "tps": {"a": 1}, "n": [1]}"#.to_owned()).expect("JSON");
        let containers = containers();
        let node = ContainedNode::new(JsonPiece::new(&text), &containers);
        pretty_assertions::assert_eq!(
            ["speed", "tps", "n"].map(|name| node.member(name).expect("the member").node_kind()),
            [NodeKind::Array, NodeKind::Object, NodeKind::Array]
        );
        pretty_assertions::assert_eq!(node.node_kind(), NodeKind::Object);
    }

    #[test]
    fn a_map_of_one_key_holding_an_array_is_that_array() {
        let text = RawValue::from_string(r#"{"speed": {"a": [1, 2]}}"#.to_owned()).expect("JSON");
        let containers = containers();
        let node = ContainedNode::new(JsonPiece::new(&text), &containers);
        pretty_assertions::assert_eq!(numbers(node.member("speed").expect("the member")), vec!["1".to_owned(), "2".to_owned()]);
    }

    #[test]
    fn without_a_nest_term_the_members_keep_the_count_of_the_node_below() {
        let text = RawValue::from_string(r#"{"tps": ["a"], "speed": {"a": 1}, "x": 2}"#.to_owned()).expect("JSON");
        let mut containers = ContainerTerms::none();
        containers.contain("tps", TermContainer::Set);
        containers.contain("speed", TermContainer::Map);
        let NodeShape::Object(members) = ContainedNode::new(JsonPiece::new(&text), &containers).walk() else {
            panic!("an object");
        };
        pretty_assertions::assert_eq!(members.size_hint(), (3, Some(3)));
        let nesting = self::containers();
        let NodeShape::Object(members) = ContainedNode::new(JsonPiece::new(&text), &nesting).walk() else {
            panic!("an object");
        };
        pretty_assertions::assert_eq!(members.size_hint(), (0, None));
    }
}
