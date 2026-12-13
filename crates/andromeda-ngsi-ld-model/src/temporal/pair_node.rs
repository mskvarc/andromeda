//! The instance one `[value, instant]` pair of the simplified temporal
//! representation stands for (ETSI GS CIM 009 clause 4.5.9), read as a compact
//! node.
//!
//! The pair's value is admitted once, where a refusal of it is located at the
//! pair, and is handed over as that literal; a value nested in it is read in
//! place from the literal's text. The pair's instant is handed over as the
//! string it is. Neither member is written as text again.
//!
//! A node takes no more room than a piece of text, so the elements or members
//! of a value nested in the pair's value are handed over in the vector the
//! text reader read them into.

use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError, piece::JsonPiece};
use andromeda_ngsi_ld_representation::compact_node::{CompactNode, NodeKind, NodeShape, compact_member_name::CompactMemberName, string_node::StringNode};
use serde::de::DeserializeSeed;
use std::{borrow::Cow, iter::Map};

/// One member of the instance a pair stands for, as the pair's reading holds
/// it.
#[derive(Debug)]
pub(crate) enum PairMember<'n> {
    /// The pair's value, admitted.
    Value(JsonLiteral),
    /// The pair's instant, unescaped.
    Instant(Cow<'n, str>),
}

/// One node of the instance a pair stands for.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PairNode<'n> {
    /// A member the pair's reading holds.
    Held(&'n PairMember<'n>),
    /// A value nested in the pair's value, read in place from its literal.
    Nested(JsonPiece<'n>),
}

/// What a node of the instance is read from.
#[derive(Clone, Copy)]
enum Source<'n> {
    /// The text of the pair's value, or of a value nested in it.
    Piece(JsonPiece<'n>),
    /// The pair's instant.
    Instant(&'n str),
}

/// The elements of an array nested in the pair's value, each read in place.
type NestedElements<'n> = Map<<JsonPiece<'n> as CompactNode<'n>>::Elements, fn(JsonPiece<'n>) -> PairNode<'n>>;

/// The members of an object nested in the pair's value, each read in place.
type NestedMembers<'n> = Map<<JsonPiece<'n> as CompactNode<'n>>::Members, fn((CompactMemberName<'n>, JsonPiece<'n>)) -> (CompactMemberName<'n>, PairNode<'n>)>;

impl<'n> PairNode<'n> {
    /// What the node is read from.
    fn source(self) -> Source<'n> {
        match self {
            PairNode::Held(PairMember::Value(literal)) => Source::Piece(literal.piece()),
            PairNode::Held(PairMember::Instant(instant)) => Source::Instant(instant),
            PairNode::Nested(piece) => Source::Piece(piece),
        }
    }
}

/// The walk of `piece`, a value of the pair's value, each child read in place.
fn nested_walk<'n>(piece: JsonPiece<'n>) -> NodeShape<'n, NestedElements<'n>, NestedMembers<'n>> {
    let element: fn(JsonPiece<'n>) -> PairNode<'n> = PairNode::Nested;
    let member: fn((CompactMemberName<'n>, JsonPiece<'n>)) -> (CompactMemberName<'n>, PairNode<'n>) = |(name, member)| (name, PairNode::Nested(member));
    piece.walk().map_children(|elements| elements.map(element), |members| members.map(member))
}

impl<'n> CompactNode<'n> for PairNode<'n> {
    type Elements = NestedElements<'n>;
    type Members = NestedMembers<'n>;

    fn walk(self) -> NodeShape<'n, NestedElements<'n>, NestedMembers<'n>> {
        match self.source() {
            Source::Piece(piece) => nested_walk(piece),
            Source::Instant(instant) => NodeShape::String(Cow::Borrowed(instant)),
        }
    }

    fn literal(self) -> Result<JsonLiteral, JsonLiteralError> {
        match self {
            PairNode::Held(PairMember::Value(literal)) => Ok(literal.clone()),
            PairNode::Held(PairMember::Instant(instant)) => StringNode::new(instant).literal(),
            PairNode::Nested(piece) => piece.literal(),
        }
    }

    fn decoded_by<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S) -> Result<T, sonic_rs::Error> {
        match self.source() {
            Source::Piece(piece) => piece.decoded_by(seed),
            Source::Instant(instant) => StringNode::new(instant).decoded_by(seed),
        }
    }

    fn is_null(self) -> bool {
        match self.source() {
            Source::Piece(piece) => piece.is_null(),
            Source::Instant(_) => false,
        }
    }

    fn node_kind(self) -> NodeKind {
        match self.source() {
            Source::Piece(piece) => piece.node_kind(),
            Source::Instant(_) => NodeKind::Leaf,
        }
    }

    fn member(self, name: &str) -> Option<PairNode<'n>> {
        match self.source() {
            Source::Piece(piece) => piece.member(name).map(PairNode::Nested),
            Source::Instant(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::pair_node::{PairMember, PairNode};
    use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
    use andromeda_ngsi_ld_lexicon::time::date_time::NgsiLdDateTime;
    use andromeda_ngsi_ld_representation::compact_node::{CompactNode, NodeKind, NodeShape};
    use std::{borrow::Cow, mem::size_of, ptr};

    #[test]
    fn a_pair_node_takes_no_more_room_than_a_piece_of_text() {
        pretty_assertions::assert_eq!(size_of::<PairNode<'_>>(), size_of::<JsonPiece<'_>>());
    }

    #[test]
    fn the_value_is_handed_over_as_the_literal_it_was_admitted_as() {
        let value = PairMember::Value(JsonLiteral::admit(r#"{"b":[1.50,"x"],"a":null}"#).expect("a literal"));
        let PairMember::Value(admitted) = &value else {
            panic!("the value");
        };
        let literal = PairNode::Held(&value).literal().expect("a literal");
        assert!(ptr::eq(literal.text(), admitted.text()));
        pretty_assertions::assert_eq!(literal.text(), r#"{"b":[1.5,"x"],"a":null}"#);
    }

    #[test]
    fn a_value_nested_in_the_value_reads_as_the_piece_of_the_literal_it_is() {
        let value = PairMember::Value(JsonLiteral::admit(r#"{"b":[1.50,"x"],"a":null}"#).expect("a literal"));
        let node = PairNode::Held(&value);
        pretty_assertions::assert_eq!(node.node_kind(), NodeKind::Object);
        assert!(!node.is_null());
        let Some(PairNode::Nested(list)) = node.member("b") else {
            panic!("the member b");
        };
        pretty_assertions::assert_eq!(list.text(), r#"[1.5,"x"]"#);
        assert!(node.member("a").is_some_and(CompactNode::is_null));
        let NodeShape::Array(elements) = PairNode::Nested(list).shape() else {
            panic!("an array");
        };
        pretty_assertions::assert_eq!(
            elements
                .iter()
                .map(|element| element.literal().map(|literal| literal.text().to_owned()).ok())
                .collect::<Vec<_>>(),
            [Some("1.5".to_owned()), Some(r#""x""#.to_owned())]
        );
    }

    #[test]
    fn the_instant_reads_as_the_string_it_is() {
        let instant = PairMember::Instant(Cow::Borrowed("2022-08-09T18:25:02Z"));
        let node = PairNode::Held(&instant);
        assert!(matches!(node.walk(), NodeShape::String(Cow::Borrowed("2022-08-09T18:25:02Z"))));
        pretty_assertions::assert_eq!(node.node_kind(), NodeKind::Leaf);
        assert!(!node.is_null() && node.member("a").is_none());
        pretty_assertions::assert_eq!(node.literal().expect("a literal").text(), r#""2022-08-09T18:25:02Z""#);
        pretty_assertions::assert_eq!(
            node.decoded::<NgsiLdDateTime>().expect("an instant"),
            JsonPiece::new(r#""2022-08-09T18:25:02Z""#).decoded::<NgsiLdDateTime>().expect("an instant")
        );
    }
}
