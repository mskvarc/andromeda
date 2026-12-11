//! A member read as its own type with the NGSI-LD Null told apart.
//!
//! A member of an update fragment may hold the NGSI-LD Null whatever its type
//! (clause 4.5.0), so the string is told from a value before the value is
//! read. The member's own type still drives the reading: it asks for what it
//! reads, and the request reaches the deserializer it would reach unwrapped.
//! A request for the text as written (the newtype a [`JsonLiteral`] or a raw
//! JSON value asks for) goes to the deserializer as it is, so the value keeps
//! its spelling, every number exact; any other request is put as a request
//! for any value, so a string is seen before the member's type refuses it,
//! and the value is handed on as the member's type asked for it. Members of an
//! object the reading opens come from the deserializer's own members, so a
//! deserializer that reads names through the terms of a context still reads
//! them.
//!
//! The Null is reported as an error, which ends the member's reading at once;
//! the sighting is recorded beside it, so the caller tells the Null from a
//! refusal.
//!
//! [`JsonLiteral`]: andromeda_json_literal::JsonLiteral

use andromeda_json_literal::{LITERAL_CAPTURE, piece::JsonPiece};
use andromeda_ngsi_ld_number::json_value::reader_tokens::is_reader_token;
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::is_ngsi_ld_null;
use serde::{
    Deserializer,
    de::{
        EnumAccess,
        Error as DeserializeError,
        MapAccess,
        SeqAccess,
        Unexpected,
        Visitor,
        value::{BorrowedStrDeserializer, MapAccessDeserializer, StrDeserializer, StringDeserializer},
    },
    forward_to_deserialize_any,
};
use std::{cell::Cell, fmt};
use thiserror::Error;

/// Whether a member's reading met the NGSI-LD Null.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NullSighting {
    /// The reading met no Null.
    #[default]
    Unseen,
    /// The reading met the Null and stopped there.
    Seen,
}

/// The error that stops a reading at the NGSI-LD Null; the caller reads the
/// sighting instead of the error.
#[derive(Debug, Error)]
#[error("the member holds the NGSI-LD Null")]
struct NullMet;

/// How the value a visitor is handed stands for what was asked.
#[derive(Clone, Copy, Debug)]
enum Asked {
    /// A value, handed on as it is.
    Value,
    /// A value read as an enum: a string is a unit variant, an object a
    /// variant with content.
    Enum,
    /// The text of a value as written: a string handed over is the value's
    /// JSON text.
    Written,
}

/// A deserializer that reads through `inner` and stops at the NGSI-LD Null.
pub(crate) struct NullSpotting<'s, D> {
    /// The deserializer the member is read from.
    inner: D,
    /// Where the sighting of the Null is recorded.
    sighting: &'s Cell<NullSighting>,
}

impl<'s, D> NullSpotting<'s, D> {
    /// Read through `inner`, recording a sighting of the Null in `sighting`.
    pub(crate) const fn new(inner: D, sighting: &'s Cell<NullSighting>) -> NullSpotting<'s, D> {
        NullSpotting { inner, sighting }
    }
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for NullSpotting<'_, D> {
    type Error = D::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
        self.inner.deserialize_any(Spotted::new(visitor, self.sighting, Asked::Value))
    }

    fn deserialize_enum<V: Visitor<'de>>(self, _name: &'static str, _variants: &'static [&'static str], visitor: V) -> Result<V::Value, D::Error> {
        self.inner.deserialize_any(Spotted::new(visitor, self.sighting, Asked::Enum))
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value, D::Error> {
        if name == LITERAL_CAPTURE {
            self.inner.deserialize_newtype_struct(name, Spotted::new(visitor, self.sighting, Asked::Value))
        } else if is_reader_token(name) {
            self.inner
                .deserialize_newtype_struct(name, Spotted::new(visitor, self.sighting, Asked::Written))
        } else {
            self.deserialize_any(visitor)
        }
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct seq tuple tuple_struct map struct
        identifier ignored_any
    }
}

/// A visitor that hands every value on to `visitor` and stops at the NGSI-LD
/// Null.
struct Spotted<'s, V> {
    /// The visitor of the member's own type.
    visitor: V,
    /// Where the sighting of the Null is recorded.
    sighting: &'s Cell<NullSighting>,
    /// How a handed value stands for what was asked.
    asked: Asked,
}

impl<'s, V> Spotted<'s, V> {
    /// Hand values on to `visitor`, as `asked` says they stand.
    const fn new(visitor: V, sighting: &'s Cell<NullSighting>, asked: Asked) -> Spotted<'s, V> {
        Spotted { visitor, sighting, asked }
    }
}

impl<'de, V: Visitor<'de>> Spotted<'_, V> {
    /// Stop at the string `text` when it spells the Null, or refuse the text
    /// of a JSON `null` handed over as written, which clause 4.5.0 rules out
    /// as a value.
    fn checked<E: DeserializeError>(&self, text: &str) -> Result<(), E> {
        match self.asked {
            Asked::Value | Asked::Enum if is_ngsi_ld_null(text) => Err(self.met()),
            Asked::Value | Asked::Enum => Ok(()),
            Asked::Written => {
                let written = JsonPiece::new(text);
                if written.as_str().is_some_and(|value| is_ngsi_ld_null(&value)) {
                    Err(self.met())
                } else if written.text().trim() == "null" {
                    Err(E::invalid_type(Unexpected::Unit, &self.visitor))
                } else {
                    Ok(())
                }
            }
        }
    }

    /// The error that stops the reading at the Null, its sighting recorded.
    fn met<E: DeserializeError>(&self) -> E {
        self.sighting.set(NullSighting::Seen);
        E::custom(NullMet)
    }
}

/// Implements the visits of values that are never the Null by handing each
/// on to the wrapped visitor unchanged: `name => type` per visit.
macro_rules! handed_on {
    ($($visit:ident => $value:ty),* $(,)?) => {
        $(
            fn $visit<E: DeserializeError>(self, value: $value) -> Result<V::Value, E> {
                self.visitor.$visit(value)
            }
        )*
    };
}

impl<'de, V: Visitor<'de>> Visitor<'de> for Spotted<'_, V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.visitor.expecting(formatter)
    }

    handed_on! {
        visit_bool => bool,
        visit_i8 => i8,
        visit_i16 => i16,
        visit_i32 => i32,
        visit_i64 => i64,
        visit_i128 => i128,
        visit_u8 => u8,
        visit_u16 => u16,
        visit_u32 => u32,
        visit_u64 => u64,
        visit_u128 => u128,
        visit_f32 => f32,
        visit_f64 => f64,
        visit_char => char,
        visit_bytes => &[u8],
        visit_borrowed_bytes => &'de [u8],
        visit_byte_buf => Vec<u8>,
    }

    fn visit_str<E: DeserializeError>(self, text: &str) -> Result<V::Value, E> {
        self.checked(text)?;
        match self.asked {
            Asked::Enum => self.visitor.visit_enum(StrDeserializer::new(text)),
            Asked::Value | Asked::Written => self.visitor.visit_str(text),
        }
    }

    fn visit_borrowed_str<E: DeserializeError>(self, text: &'de str) -> Result<V::Value, E> {
        self.checked(text)?;
        match self.asked {
            Asked::Enum => self.visitor.visit_enum(BorrowedStrDeserializer::new(text)),
            Asked::Value | Asked::Written => self.visitor.visit_borrowed_str(text),
        }
    }

    fn visit_string<E: DeserializeError>(self, text: String) -> Result<V::Value, E> {
        self.checked(&text)?;
        match self.asked {
            Asked::Enum => self.visitor.visit_enum(StringDeserializer::new(text)),
            Asked::Value | Asked::Written => self.visitor.visit_string(text),
        }
    }

    // Clause 4.5.0: "null cannot be used as a value in NGSI-LD".
    fn visit_unit<E: DeserializeError>(self) -> Result<V::Value, E> {
        Err(E::invalid_type(Unexpected::Unit, &self.visitor))
    }

    fn visit_none<E: DeserializeError>(self) -> Result<V::Value, E> {
        Err(E::invalid_type(Unexpected::Unit, &self.visitor))
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<V::Value, D::Error> {
        self.visitor.visit_some(NullSpotting::new(deserializer, self.sighting))
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<V::Value, D::Error> {
        self.visitor.visit_newtype_struct(NullSpotting::new(deserializer, self.sighting))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, elements: A) -> Result<V::Value, A::Error> {
        self.visitor.visit_seq(elements)
    }

    fn visit_map<A: MapAccess<'de>>(self, members: A) -> Result<V::Value, A::Error> {
        match self.asked {
            Asked::Enum => self.visitor.visit_enum(MapAccessDeserializer::new(members)),
            Asked::Value | Asked::Written => self.visitor.visit_map(members),
        }
    }

    fn visit_enum<A: EnumAccess<'de>>(self, variant: A) -> Result<V::Value, A::Error> {
        self.visitor.visit_enum(variant)
    }
}
