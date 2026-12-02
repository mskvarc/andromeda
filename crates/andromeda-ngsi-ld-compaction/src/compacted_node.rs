//! A compacted document read as the compact model reads any compact tree.
//!
//! The compact model's reading ([`CompactNode`]) is the one a request gets, so
//! a compacted entity becomes exactly the [`Entity`] its JSON would read as. A
//! geometry the walk kept typed is handed over as the typed geometry it is;
//! a value the model holds as JSON is written from the tree and admitted.
//!
//! [`Entity`]: andromeda_ngsi_ld_model::entity::Entity

use crate::compacted::Compacted;
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_geometry::written_geometry::WrittenGeometry;
use andromeda_ngsi_ld_representation::compact_node::{CompactNode, NodeShape, WalkedChildren};
use serde::de::DeserializeSeed;
use std::{borrow::Cow, collections::btree_map::Iter as MemberIter, slice::Iter, sync::Arc};

/// The members of a compacted object, in the order of their names, each name
/// borrowed from the tree.
#[derive(Debug)]
pub(crate) struct CompactedMembers<'n, 'a>(MemberIter<'n, Arc<str>, Compacted<'a>>);

impl<'n, 'a> Iterator for CompactedMembers<'n, 'a> {
    type Item = (Cow<'n, str>, &'n Compacted<'a>);

    fn next(&mut self) -> Option<(Cow<'n, str>, &'n Compacted<'a>)> {
        self.0.next().map(|(name, value)| (Cow::Borrowed(&**name), value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl WalkedChildren for CompactedMembers<'_, '_> {}

impl<'a: 'n, 'n> CompactNode<'n> for &'n Compacted<'a> {
    type Elements = Iter<'n, Compacted<'a>>;
    type Members = CompactedMembers<'n, 'a>;
    type Unreadable = serde_json::Error;

    fn walk(self) -> NodeShape<'n, Iter<'n, Compacted<'a>>, CompactedMembers<'n, 'a>> {
        match self {
            Compacted::Null => NodeShape::Null,
            Compacted::Boolean(flag) => NodeShape::Boolean(*flag),
            Compacted::Number(number) => NodeShape::Number(Cow::Borrowed(number.as_str())),
            Compacted::String(text) => NodeShape::String(Cow::Borrowed(text)),
            Compacted::Array(items) => NodeShape::Array(items.iter()),
            Compacted::Object(members) => NodeShape::Object(CompactedMembers(members.iter())),
            Compacted::Geometry(form) => NodeShape::Geometry(form),
        }
    }

    fn literal(self) -> Result<Result<JsonLiteral, JsonLiteralError>, serde_json::Error> {
        serde_json::to_string(self).map(|text| JsonLiteral::admit(&text))
    }

    fn decoded_by<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S) -> Result<Result<T, serde_json::Error>, serde_json::Error> {
        serde_json::to_string(self).map(|text| seed.deserialize(&mut serde_json::Deserializer::from_str(&text)))
    }

    fn read_geometry(self) -> Result<Result<WrittenGeometry, serde_json::Error>, serde_json::Error> {
        serde_json::to_string(self).map(|text| serde_json::from_str(&text))
    }
}
