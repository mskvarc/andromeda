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

use andromeda_json_literal::processor_json::ProcessorJsonReader;
use andromeda_ngsi_ld_geometry::form::GeometryForm;
use andromeda_ngsi_ld_lexicon::uri::Uri;
use andromeda_ngsi_ld_number::json_value::reader_private_members::SERDE_JSON_PRIVATE_NUMBER_MEMBER;
use jsonld_syntax::NumberBuf;
use serde::{Serialize, Serializer, ser::SerializeStruct};
use std::{
    collections::{BTreeMap, btree_map::Iter as MemberIter},
    sync::Arc,
};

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
}

/// The members of one compacted object, by name.
#[derive(Debug, Clone, Default)]
pub(crate) struct CompactedObject<'a>(BTreeMap<Arc<str>, Compacted<'a>>);

impl<'a> CompactedObject<'a> {
    /// An object without members.
    pub(crate) const fn new() -> CompactedObject<'a> {
        CompactedObject(BTreeMap::new())
    }

    /// Set the member `key` to `value`, replacing whatever it held.
    pub(crate) fn insert(&mut self, key: Arc<str>, value: Compacted<'a>) {
        self.0.insert(key, value);
    }

    /// The member `key`.
    pub(crate) fn get(&self, key: &str) -> Option<&Compacted<'a>> {
        self.0.get(key)
    }

    /// The member `key`, for mutation.
    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut Compacted<'a>> {
        self.0.get_mut(key)
    }

    /// How many members the object has.
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// The members, in the order of their names.
    pub(crate) fn iter(&self) -> MemberIter<'_, Arc<str>, Compacted<'a>> {
        self.0.iter()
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
        }
    }
}

impl<'a> Compacted<'a> {
    /// The value as an object, for mutation, when it is one.
    pub(crate) const fn as_object_mut(&mut self) -> Option<&mut CompactedObject<'a>> {
        match self {
            Compacted::Object(members) => Some(members),
            Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_) => None,
        }
    }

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
            | Compacted::Uri(_)) => other,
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
        let mut object = CompactedObject::new();
        for (key, value) in members {
            object.insert(Arc::from(key), value);
        }
        Compacted::Object(object)
    }
}
