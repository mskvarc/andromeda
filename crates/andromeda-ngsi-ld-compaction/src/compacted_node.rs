//! A compacted document read as the compact model reads any compact tree.
//!
//! The compact model's reading ([`CompactNode`]) is the one a request gets, so
//! a compacted entity becomes exactly the [`Entity`] its JSON would read as. A
//! geometry the walk kept typed is handed over as the typed geometry it is,
//! a URI it kept typed as the string it spells, carrying the URI, and a type
//! name it checked as the string it spells, carrying the name. A member's
//! name is handed over as the attribute name the walk checked its key as,
//! when it checked one. A typed member is decoded straight from the tree, and
//! a value the model holds as JSON is admitted by writing its canonical text
//! from the tree; no JSON text of a member is written to be read back.
//!
//! [`Entity`]: andromeda_ngsi_ld_model::entity::Entity

use crate::{
    compacted::Compacted,
    compacted_children::{CompactedElements, CompactedMembers},
    compacted_deserializer::CompactedDeserializer,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_geometry::written_geometry::WrittenGeometry;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, uri::Uri};
use andromeda_ngsi_ld_representation::compact_node::{CompactNode, NodeShape};
use serde::{Deserialize, de::DeserializeSeed};
use serde_json::Deserializer as JsonReader;
use std::borrow::Cow;

impl<'a: 'n, 'n> CompactNode<'n> for &'n Compacted<'a> {
    type Elements = CompactedElements<'n, 'a>;
    type Members = CompactedMembers<'n, 'a>;

    fn walk(self) -> NodeShape<'n, CompactedElements<'n, 'a>, CompactedMembers<'n, 'a>> {
        match self {
            Compacted::Null => NodeShape::Null,
            Compacted::Boolean(flag) => NodeShape::Boolean(*flag),
            Compacted::Number(number) => NodeShape::Number(Cow::Borrowed(number.as_str())),
            Compacted::String(text) => NodeShape::String(Cow::Borrowed(text)),
            Compacted::Uri(uri) => NodeShape::String(Cow::Borrowed(uri.as_str())),
            Compacted::TypeName(name) => NodeShape::String(Cow::Borrowed(name.as_str())),
            Compacted::Array(items) => NodeShape::Array(CompactedElements::new(items)),
            Compacted::Object(members) => NodeShape::Object(CompactedMembers::new(members)),
            Compacted::Geometry(form) => NodeShape::Geometry(form),
        }
    }

    fn is_null(self) -> bool {
        Compacted::is_null(self)
    }

    fn stored_uri(self) -> Option<&'n Uri> {
        match self {
            Compacted::Uri(uri) => Some(uri),
            Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Object(_)
            | Compacted::Geometry(_)
            | Compacted::TypeName(_) => None,
        }
    }

    fn checked_type_name(self) -> Option<&'n EntityTypeName> {
        match self {
            Compacted::TypeName(name) => Some(name),
            Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Object(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_) => None,
        }
    }

    fn checked_type_names(self) -> Option<Vec<EntityTypeName>> {
        match self {
            Compacted::Array(items) => {
                // clone: the reader owns its names, the tree keeps the checked ones
                let names = items.iter().map(|item| item.checked_type_name().cloned()).collect::<Option<Vec<_>>>()?;
                (!names.is_empty()).then_some(names)
            }
            Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Object(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_) => None,
        }
    }

    fn literal(self) -> Result<JsonLiteral, JsonLiteralError> {
        JsonLiteral::admit_value(self)
    }

    fn decoded_by<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S) -> Result<T, serde_json::Error> {
        match self {
            Compacted::Geometry(form) => serde_json::to_string(form).and_then(|text| seed.deserialize(&mut JsonReader::from_str(&text))),
            Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Object(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_) => seed.deserialize(CompactedDeserializer(self)),
        }
    }

    fn read_geometry(self) -> Result<WrittenGeometry, serde_json::Error> {
        match self {
            Compacted::Geometry(form) => serde_json::to_string(form).and_then(|text| serde_json::from_str(&text)),
            Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Object(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_) => WrittenGeometry::deserialize(CompactedDeserializer(self)),
        }
    }
}

#[cfg(test)]
mod tests;
