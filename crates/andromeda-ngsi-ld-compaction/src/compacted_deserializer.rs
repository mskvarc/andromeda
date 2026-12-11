//! Decoding a value straight from the compacted tree.
//!
//! A typed member of a compacted entity (an identifier, a `DateTime`, a unit
//! code, a language map, a written geometry) is decoded by its own decoding,
//! driven by the tree rather than by text: each node is handed over as the
//! JSON reader hands over the same value written as JSON, so a member decodes
//! exactly as its text would. A string and a member name are handed over
//! borrowed from the tree; a number is handed to the JSON reader over its own
//! spelling, so every number decodes, and is refused, exactly as that reader
//! decodes it; an array and an object are visited in place. A value asked for
//! as written is handed over as its JSON text: a number as its spelling, any
//! other node written out once, so a JSON literal keeps every number's
//! spelling.
//!
//! A geometry the walk kept typed is read by its shape as the value of a
//! `GeoProperty`, never decoded inside another value, so the tree has nothing
//! to hand over for one and refuses it.

use crate::{
    compacted::Compacted,
    compacted_children::{Variant, visit_elements, visit_members},
};
use andromeda_ngsi_ld_number::json_value::reader_tokens::is_reader_token;
use serde::de::{Deserializer, Error as DeserializeError, Unexpected, Visitor, value::BorrowedStrDeserializer};
use sonic_rs::{Deserializer as JsonReader, Error as JsonError, Read as JsonText};
use thiserror::Error;

/// A compacted node decoded as the value it is.
#[derive(Clone, Copy)]
pub(crate) struct CompactedDeserializer<'n, 'a>(pub(crate) &'n Compacted<'a>);

/// A member name decoded as the string it is, or as what the JSON reader reads
/// a member name of its text as.
#[derive(Clone, Copy)]
pub(crate) struct NameDeserializer<'n>(pub(crate) &'n str);

/// Read `text` with the JSON reader by `read`, refusing text left over.
fn read_text<'n, T>(text: &'n str, read: impl FnOnce(&mut JsonReader<JsonText<'n>>) -> Result<T, JsonError>) -> Result<T, JsonError> {
    let mut reader = JsonReader::from_str(text);
    let value = read(&mut reader)?;
    reader.end()?;
    Ok(value)
}

/// The refusal of `node`, which is not what `visitor` decodes.
pub(crate) fn mismatched<'n>(node: &'n Compacted<'_>, visitor: &impl Visitor<'n>) -> JsonError {
    let unexpected = match node {
        Compacted::Null => Unexpected::Unit,
        Compacted::Boolean(flag) => Unexpected::Bool(*flag),
        Compacted::Number(number) => Unexpected::Other(number.as_str()),
        Compacted::String(text) => Unexpected::Str(text),
        Compacted::Uri(uri) => Unexpected::Str(uri.as_str()),
        Compacted::TypeName(name) => Unexpected::Str(name.as_str()),
        Compacted::Array(_) => Unexpected::Seq,
        Compacted::Object(_) => Unexpected::Map,
        Compacted::Geometry(_) => return typed_geometry(),
    };
    JsonError::invalid_type(unexpected, visitor)
}

/// A geometry the walk kept typed met inside a value being decoded: such a
/// geometry is read by its shape as the whole value of a `GeoProperty`.
#[derive(Debug, Error)]
#[error("a geometry held typed is read as the value of a GeoProperty, not decoded inside another value")]
struct TypedGeometryInside;

/// The refusal of a geometry the walk kept typed.
fn typed_geometry() -> JsonError {
    JsonError::custom(TypedGeometryInside)
}

/// Expands to the deserializer methods named, each handing the node over as
/// `$read` decides with the JSON reader's method of the same name.
macro_rules! read_by_reader {
    ($read:ident: $($method:ident),+ $(,)?) => {
        $(
            fn $method<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
                self.$read(visitor, |reader, visitor| reader.$method(visitor))
            }
        )+
    };
}

impl<'n> CompactedDeserializer<'n, '_> {
    /// A number node read by `read` with the JSON reader over its spelling;
    /// any other node refused as what `visitor` does not decode.
    fn number<V: Visitor<'n>>(
        self,
        visitor: V,
        read: impl FnOnce(&mut JsonReader<JsonText<'n>>, V) -> Result<V::Value, JsonError>,
    ) -> Result<V::Value, JsonError> {
        match self.0 {
            Compacted::Number(number) => read_text(number.as_str(), |reader| read(reader, visitor)),
            node @ (Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Object(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_)) => Err(mismatched(node, &visitor)),
        }
    }
}

impl<'n> CompactedDeserializer<'n, '_> {
    /// The node handed over as written, as the JSON reader hands over a value
    /// asked for by one of its own newtype names: a number as its spelling,
    /// any other node as the JSON text it writes as.
    fn written<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        match self.0 {
            Compacted::Number(number) => visitor.visit_borrowed_str(number.as_str()),
            Compacted::Geometry(_) => Err(typed_geometry()),
            node @ (Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Object(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_)) => visitor.visit_str(&sonic_rs::to_string(node)?),
        }
    }
}

impl<'n> Deserializer<'n> for CompactedDeserializer<'n, '_> {
    type Error = JsonError;

    read_by_reader!(number: deserialize_i8, deserialize_i16, deserialize_i32, deserialize_i64, deserialize_i128, deserialize_u8, deserialize_u16, deserialize_u32, deserialize_u64, deserialize_u128, deserialize_f32, deserialize_f64);

    fn deserialize_any<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        match self.0 {
            Compacted::Null => visitor.visit_unit(),
            Compacted::Boolean(flag) => visitor.visit_bool(*flag),
            Compacted::Number(number) => read_text(number.as_str(), |reader| reader.deserialize_any(visitor)),
            Compacted::String(text) => visitor.visit_borrowed_str(text),
            Compacted::Uri(uri) => visitor.visit_borrowed_str(uri.as_str()),
            Compacted::TypeName(name) => visitor.visit_borrowed_str(name.as_str()),
            Compacted::Array(items) => visit_elements(items, visitor),
            Compacted::Object(members) => visit_members(members, visitor),
            Compacted::Geometry(_) => Err(typed_geometry()),
        }
    }

    fn deserialize_bool<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        match self.0 {
            Compacted::Boolean(flag) => visitor.visit_bool(*flag),
            Compacted::Null
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Object(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_) => self.number(visitor, |reader, visitor| reader.deserialize_bool(visitor)),
        }
    }

    fn deserialize_char<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        self.deserialize_str(visitor)
    }

    fn deserialize_str<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        match self.0 {
            Compacted::String(text) => visitor.visit_borrowed_str(text),
            Compacted::Uri(uri) => visitor.visit_borrowed_str(uri.as_str()),
            Compacted::TypeName(name) => visitor.visit_borrowed_str(name.as_str()),
            Compacted::Null | Compacted::Boolean(_) | Compacted::Number(_) | Compacted::Array(_) | Compacted::Object(_) | Compacted::Geometry(_) => {
                self.number(visitor, |reader, visitor| reader.deserialize_str(visitor))
            }
        }
    }

    fn deserialize_string<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        self.deserialize_str(visitor)
    }

    fn deserialize_identifier<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        self.deserialize_str(visitor)
    }

    fn deserialize_bytes<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        match self.0 {
            Compacted::String(text) => visitor.visit_borrowed_bytes(text.as_bytes()),
            Compacted::Uri(uri) => visitor.visit_borrowed_bytes(uri.as_str().as_bytes()),
            Compacted::TypeName(name) => visitor.visit_borrowed_bytes(name.as_str().as_bytes()),
            Compacted::Array(items) => visit_elements(items, visitor),
            Compacted::Null | Compacted::Boolean(_) | Compacted::Number(_) | Compacted::Object(_) | Compacted::Geometry(_) => {
                self.number(visitor, |reader, visitor| reader.deserialize_bytes(visitor))
            }
        }
    }

    fn deserialize_byte_buf<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_option<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        match self.0 {
            Compacted::Null => visitor.visit_none(),
            Compacted::Number(number) => read_text(number.as_str(), |reader| reader.deserialize_option(visitor)),
            Compacted::Boolean(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Object(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_) => visitor.visit_some(self),
        }
    }

    fn deserialize_unit<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        match self.0 {
            Compacted::Null => visitor.visit_unit(),
            Compacted::Boolean(_)
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Object(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_) => self.number(visitor, |reader, visitor| reader.deserialize_unit(visitor)),
        }
    }

    fn deserialize_unit_struct<V: Visitor<'n>>(self, _name: &'static str, visitor: V) -> Result<V::Value, JsonError> {
        self.deserialize_unit(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'n>>(self, name: &'static str, visitor: V) -> Result<V::Value, JsonError> {
        if is_reader_token(name) {
            return self.written(visitor);
        }
        match self.0 {
            Compacted::Number(number) => read_text(number.as_str(), |reader| reader.deserialize_newtype_struct(name, visitor)),
            Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Object(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_) => visitor.visit_newtype_struct(self),
        }
    }

    fn deserialize_seq<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        match self.0 {
            Compacted::Array(items) => visit_elements(items, visitor),
            Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Object(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_) => self.number(visitor, |reader, visitor| reader.deserialize_seq(visitor)),
        }
    }

    fn deserialize_tuple<V: Visitor<'n>>(self, _len: usize, visitor: V) -> Result<V::Value, JsonError> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'n>>(self, _name: &'static str, _len: usize, visitor: V) -> Result<V::Value, JsonError> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        match self.0 {
            Compacted::Object(members) => visit_members(members, visitor),
            Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Array(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_) => self.number(visitor, |reader, visitor| reader.deserialize_map(visitor)),
        }
    }

    fn deserialize_struct<V: Visitor<'n>>(self, name: &'static str, fields: &'static [&'static str], visitor: V) -> Result<V::Value, JsonError> {
        match self.0 {
            Compacted::Array(items) => visit_elements(items, visitor),
            Compacted::Object(members) => visit_members(members, visitor),
            Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_) => self.number(visitor, |reader, visitor| reader.deserialize_struct(name, fields, visitor)),
        }
    }

    fn deserialize_enum<V: Visitor<'n>>(self, name: &'static str, variants: &'static [&'static str], visitor: V) -> Result<V::Value, JsonError> {
        match self.0 {
            Compacted::String(text) => visitor.visit_enum(BorrowedStrDeserializer::<JsonError>::new(text)),
            Compacted::Uri(uri) => visitor.visit_enum(BorrowedStrDeserializer::<JsonError>::new(uri.as_str())),
            Compacted::TypeName(name) => visitor.visit_enum(BorrowedStrDeserializer::<JsonError>::new(name.as_str())),
            Compacted::Object(members) => {
                let mut only = members.iter();
                match (only.next(), only.next()) {
                    (Some((variant, content)), None) => visitor.visit_enum(Variant {
                        name: variant,
                        content: CompactedDeserializer(content),
                    }),
                    (Some(_), Some(_)) | (None, Some(_) | None) => Err(JsonError::invalid_length(members.len(), &"an object of one member naming the variant")),
                }
            }
            Compacted::Null | Compacted::Boolean(_) | Compacted::Number(_) | Compacted::Array(_) | Compacted::Geometry(_) => {
                self.number(visitor, |reader, visitor| reader.deserialize_enum(name, variants, visitor))
            }
        }
    }

    fn deserialize_ignored_any<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        visitor.visit_unit()
    }
}

impl<'n> NameDeserializer<'n> {
    /// The name read by `read` with the JSON reader over its text, as the
    /// reader reads a member name standing for a number or a boolean.
    fn text<V: Visitor<'n>>(
        self,
        visitor: V,
        read: impl FnOnce(&mut JsonReader<JsonText<'n>>, V) -> Result<V::Value, JsonError>,
    ) -> Result<V::Value, JsonError> {
        read_text(self.0, |reader| read(reader, visitor))
    }
}

impl<'n> Deserializer<'n> for NameDeserializer<'n> {
    type Error = JsonError;

    read_by_reader!(text: deserialize_bool, deserialize_i8, deserialize_i16, deserialize_i32, deserialize_i64, deserialize_i128, deserialize_u8, deserialize_u16, deserialize_u32, deserialize_u64, deserialize_u128, deserialize_f32, deserialize_f64);

    serde::forward_to_deserialize_any! {
        <W: Visitor<'n>>
        char str string identifier unit unit_struct seq tuple tuple_struct map struct ignored_any
    }

    fn deserialize_any<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        visitor.visit_borrowed_str(self.0)
    }

    fn deserialize_bytes<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        visitor.visit_borrowed_bytes(self.0.as_bytes())
    }

    fn deserialize_byte_buf<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_option<V: Visitor<'n>>(self, visitor: V) -> Result<V::Value, JsonError> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'n>>(self, _name: &'static str, visitor: V) -> Result<V::Value, JsonError> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'n>>(self, _name: &'static str, _variants: &'static [&'static str], visitor: V) -> Result<V::Value, JsonError> {
        visitor.visit_enum(BorrowedStrDeserializer::<JsonError>::new(self.0))
    }
}
