//! The compacted document the term walk writes.
//!
//! A compacted document is JSON, with one addition: a `GeoProperty` geometry
//! the compact model reads as the typed geometry it is can stay that geometry,
//! borrowed from the entity state, rather than being written out position by
//! position only for the model to read the positions back. Such a tree is read
//! straight into the compact model ([`crate::compacted_node`]); written out as
//! JSON, a typed geometry is written as its type and positions.
//!
//! Objects keep their members in the order of their names, which is the order
//! the JSON object of the document holds them in. A member's name and a
//! string value are shared strings, so a key the walk remembered for the
//! request, or a compacted `@type` value, is written into every entity of a
//! page without being copied.

use crate::compacted_key::CompactedKey;
use andromeda_json_literal::processor_json::ProcessorJsonReader;
use andromeda_ngsi_ld_geometry::form::GeometryForm;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, uri::Uri};
use andromeda_ngsi_ld_number::json_value::reader_private_members::SERDE_JSON_PRIVATE_NUMBER_MEMBER;
use jsonld_syntax::NumberBuf;
use serde::{Serialize, Serializer, ser::SerializeStruct};
use std::{mem, slice::Iter, sync::Arc};

/// One value of a compacted document.
#[derive(Debug, Clone)]
pub(crate) enum Compacted<'a> {
    /// `null`.
    Null,
    /// `true` or `false`.
    Boolean(bool),
    /// A number, in its compacted spelling.
    Number(NumberBuf),
    /// A string.
    String(Arc<str>),
    /// An array.
    Array(Vec<Compacted<'a>>),
    /// An object.
    Object(CompactedObject<'a>),
    /// A `GeoJSON` geometry object the compact model reads as typed, held as
    /// the geometry it is.
    Geometry(&'a GeometryForm),
    /// A string that is the stored spelling of a URI the entity holds typed
    /// (an `@id`, a Relationship's object, a `datasetId`), held as that URI:
    /// the compact model takes the URI without parsing the string again.
    Uri(&'a Uri),
    /// A string that is a type name of a node's `@type`, compacted and checked
    /// against the name grammar once per request, held as that name: the
    /// compact model takes it as the entity type name without checking the
    /// string again.
    TypeName(Arc<EntityTypeName>),
}

/// One member of a compacted object: its key and its value.
pub(crate) type CompactedMember<'a> = (CompactedKey, Compacted<'a>);

/// The members of one finished compacted object, held in the order of their
/// names compared as bytes, each name once, in one allocation.
///
/// The order is the order every reader is handed the members in, the order
/// an ordered map of the names gives. The walk writes an object through its
/// builder, which sorts the members once when the object is finished.
#[derive(Debug, Clone, Default)]
pub(crate) struct CompactedObject<'a>(Vec<CompactedMember<'a>>);

impl<'a> CompactedObject<'a> {
    /// The object holding `members`, whose names are distinct, put in name
    /// order.
    pub(crate) fn of_distinct(mut members: Vec<CompactedMember<'a>>) -> CompactedObject<'a> {
        members.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
        CompactedObject(members)
    }

    /// The object holding `members` in the order they were written, put in
    /// name order; a name written more than once keeps its first key and its
    /// last value, as setting it again in an ordered map does.
    pub(crate) fn of_written(mut members: Vec<CompactedMember<'a>>) -> CompactedObject<'a> {
        members.sort_by(|(left, _), (right, _)| left.cmp(right));
        members.dedup_by(|later, kept| {
            if *later.0 != *kept.0 {
                return false;
            }
            mem::swap(&mut later.1, &mut kept.1);
            true
        });
        CompactedObject(members)
    }

    /// How many members the object has.
    pub(crate) const fn len(&self) -> usize {
        self.0.len()
    }

    /// The members, in the order of their names.
    pub(crate) fn iter(&self) -> Iter<'_, CompactedMember<'a>> {
        self.0.iter()
    }

    /// The members, in the order of their names, given up.
    pub(crate) fn into_members(self) -> Vec<CompactedMember<'a>> {
        self.0
    }
}

impl Compacted<'_> {
    /// Whether the value is `null`.
    pub(crate) const fn is_null(&self) -> bool {
        matches!(self, Compacted::Null)
    }

    /// Whether the value is an array.
    pub(crate) const fn is_array(&self) -> bool {
        matches!(self, Compacted::Array(_))
    }

    /// The value as a string slice, when it is a string.
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Compacted::String(text) => Some(text),
            Compacted::Uri(uri) => Some(uri.as_str()),
            Compacted::TypeName(name) => Some(name.as_str()),
            Compacted::Null | Compacted::Boolean(_) | Compacted::Number(_) | Compacted::Array(_) | Compacted::Object(_) | Compacted::Geometry(_) => None,
        }
    }
}

// Hand-written: a compacted value is written as the JSON it stands for, a
// number in its compacted spelling and a typed geometry as its type and
// positions, which no derive over the variants writes. A number is handed over
// as the arbitrary-precision number token a `serde_json::Number` hands over,
// its spelling borrowed from the tree rather than copied into one.
impl Serialize for Compacted<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Compacted::Null => serializer.serialize_unit(),
            Compacted::Boolean(flag) => serializer.serialize_bool(*flag),
            Compacted::Number(number) => {
                let mut token = serializer.serialize_struct(SERDE_JSON_PRIVATE_NUMBER_MEMBER, 1)?;
                token.serialize_field(SERDE_JSON_PRIVATE_NUMBER_MEMBER, number.as_str())?;
                token.end()
            }
            Compacted::String(text) => serializer.serialize_str(text),
            Compacted::Array(items) => serializer.collect_seq(items),
            Compacted::Object(members) => serializer.collect_map(members.iter().map(|(name, value)| (&**name, value))),
            Compacted::Geometry(form) => form.serialize(serializer),
            Compacted::Uri(uri) => serializer.serialize_str(uri.as_str()),
            Compacted::TypeName(name) => serializer.serialize_str(name.as_str()),
        }
    }
}

impl<'a> Compacted<'a> {
    /// The value, held as `uri` when it is the string of `uri`'s stored
    /// spelling. A string compaction spelled otherwise (a compact IRI, an IRI
    /// relative to the base IRI) stays the string it is, for the compact model
    /// to parse.
    pub(crate) fn carrying(self, uri: &'a Uri) -> Compacted<'a> {
        match self {
            Compacted::String(text) if *text == *uri.as_str() => Compacted::Uri(uri),
            other @ (Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Object(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_)) => other,
        }
    }
}

/// Reads a JSON value the JSON-LD library compacted as the compacted value it
/// stands for, number spellings kept.
pub(crate) struct ProcessorCompacted;

impl ProcessorJsonReader for ProcessorCompacted {
    type Read = Compacted<'static>;

    fn null(&mut self) -> Compacted<'static> {
        Compacted::Null
    }

    fn boolean(&mut self, flag: bool) -> Compacted<'static> {
        Compacted::Boolean(flag)
    }

    fn number(&mut self, number: NumberBuf) -> Compacted<'static> {
        Compacted::Number(number)
    }

    fn string(&mut self, text: &str) -> Compacted<'static> {
        Compacted::String(Arc::from(text))
    }

    fn array(&mut self, items: Vec<Compacted<'static>>) -> Compacted<'static> {
        Compacted::Array(items)
    }

    fn object(&mut self, members: Vec<(String, Compacted<'static>)>) -> Compacted<'static> {
        let mut named = Vec::with_capacity(members.len());
        named.extend(members.into_iter().map(|(key, value)| (CompactedKey::from(Arc::<str>::from(key)), value)));
        Compacted::Object(CompactedObject::of_written(named))
    }
}

// Only tests read a finished object by name; production code hands its
// members over in order.
#[cfg(test)]
impl<'a> CompactedObject<'a> {
    /// The member `key`.
    pub(crate) fn get(&self, key: &str) -> Option<&Compacted<'a>> {
        let found = self.0.binary_search_by(|(name, _)| (**name).cmp(key)).ok()?;
        self.0.get(found).map(|(_, value)| value)
    }
}

#[cfg(test)]
mod tests;
