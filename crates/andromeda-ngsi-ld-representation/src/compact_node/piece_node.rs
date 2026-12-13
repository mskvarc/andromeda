//! A value of JSON text read as a compact node.
//!
//! Every value is a slice of the text it was written in, so reading a node
//! parses only its own level, into the one vector of its elements or members
//! the text reader fills, a member asked for by name is found in one pass
//! that fills none, and a value the model keeps as JSON is admitted straight
//! from its slice.

use crate::compact_node::{
    CompactNode,
    NodeKind,
    NodeShape,
    compact_member_name::{CompactMemberName, WrittenMembers},
    string_node::StringNode,
};
use andromeda_json_literal::{
    JsonLiteral,
    admission::JsonLiteralError,
    piece::{JsonKind, JsonPiece},
};
use serde::de::DeserializeSeed;
use sonic_rs::Deserializer as JsonReader;
use std::{borrow::Cow, vec::IntoIter};

impl<'n> CompactNode<'n> for JsonPiece<'n> {
    type Elements = IntoIter<JsonPiece<'n>>;
    type Members = WrittenMembers<'n, JsonPiece<'n>>;

    fn walk(self) -> NodeShape<'n, Self::Elements, Self::Members> {
        // A piece is the text of one JSON value, which always reads as the
        // value its first character announces; the reader cannot fail on it,
        // so its empty answer is never the one taken.
        match self.kind() {
            JsonKind::Null => NodeShape::Null,
            JsonKind::Boolean => NodeShape::Boolean(self.as_bool().unwrap_or_default()),
            JsonKind::Number => NodeShape::Number(Cow::Borrowed(self.text().trim())),
            JsonKind::String => NodeShape::String(self.as_str().unwrap_or(Cow::Borrowed(""))),
            JsonKind::Array => NodeShape::Array(self.elements().unwrap_or_default().into_iter()),
            JsonKind::Object => NodeShape::Object(CompactMemberName::written_members(self.members().unwrap_or_default())),
        }
    }

    fn is_null(self) -> bool {
        self.kind() == JsonKind::Null
    }

    fn node_kind(self) -> NodeKind {
        match self.kind() {
            JsonKind::Array => NodeKind::Array,
            JsonKind::Object => NodeKind::Object,
            JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::String => NodeKind::Leaf,
        }
    }

    fn member(self, name: &str) -> Option<JsonPiece<'n>> {
        JsonPiece::member(self, name)
    }

    fn literal(self) -> Result<JsonLiteral, JsonLiteralError> {
        self.to_literal()
    }

    fn decoded_by<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S) -> Result<T, sonic_rs::Error> {
        // Only the kind is looked at: the walk of an array or an object holds
        // a node per item, and held across the decode it would add the size of
        // the value to the size of what it decodes into.
        match self.kind() {
            JsonKind::String => StringNode::new(&self.as_str().unwrap_or(Cow::Borrowed(""))).decoded_by(seed),
            JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::Array | JsonKind::Object => {
                let mut reader = JsonReader::from_str(self.text());
                seed.deserialize(&mut reader).and_then(|read| reader.end().map(|()| read))
            }
        }
    }
}
