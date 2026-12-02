//! Capturing the text of a value that serializes itself as a string: a member
//! name, or the spelling `serde_json` hands over inside one of its tokens.
//!
//! JSON names a member by a string alone (IETF RFC 8259 section 4); a name
//! handed over as an integer, a finite floating-point number, a boolean, a
//! unit variant, or such a value wrapped in a newtype or `Some`, is captured
//! as the text `serde_json` quotes for it, and any other value has no name to
//! give.

use crate::{
    admission::UnwritableValue,
    canonical_writer::{WriteError, push_shortest},
};
use serde::{Serialize, Serializer, ser::Impossible};
use std::fmt::{Display, Write};
use zmij::Float;

/// Captures the text of a value serialized as a string into the string it
/// holds, unescaped.
pub(crate) struct CapturedText<'t>(pub(crate) &'t mut String);

impl CapturedText<'_> {
    /// Capture the shortest decimal that reads back to `value`, `as_double`
    /// being the same number as a double; no JSON text names a member by a
    /// number no JSON number spells.
    fn float<F: Float>(self, value: F, as_double: f64) -> Result<(), WriteError> {
        if !as_double.is_finite() {
            return Err(UnwritableValue::NameNotFinite.into());
        }
        push_shortest(self.0, value);
        Ok(())
    }

    /// Capture the text `value` displays as.
    fn displayed(self, value: impl Display) -> Result<(), WriteError> {
        Ok(write!(self.0, "{value}")?)
    }
}

/// Refuse a value that is no string.
fn no_string<T>() -> Result<T, WriteError> {
    Err(UnwritableValue::NameNotString.into())
}

impl Serializer for CapturedText<'_> {
    type Error = WriteError;
    type Ok = ();
    type SerializeMap = Impossible<(), WriteError>;
    type SerializeSeq = Impossible<(), WriteError>;
    type SerializeStruct = Impossible<(), WriteError>;
    type SerializeStructVariant = Impossible<(), WriteError>;
    type SerializeTuple = Impossible<(), WriteError>;
    type SerializeTupleStruct = Impossible<(), WriteError>;
    type SerializeTupleVariant = Impossible<(), WriteError>;

    fn serialize_str(self, text: &str) -> Result<(), WriteError> {
        self.0.push_str(text);
        Ok(())
    }

    fn serialize_char(self, character: char) -> Result<(), WriteError> {
        self.0.push(character);
        Ok(())
    }

    fn serialize_bool(self, flag: bool) -> Result<(), WriteError> {
        self.displayed(flag)
    }

    fn serialize_i8(self, number: i8) -> Result<(), WriteError> {
        self.displayed(number)
    }

    fn serialize_i16(self, number: i16) -> Result<(), WriteError> {
        self.displayed(number)
    }

    fn serialize_i32(self, number: i32) -> Result<(), WriteError> {
        self.displayed(number)
    }

    fn serialize_i64(self, number: i64) -> Result<(), WriteError> {
        self.displayed(number)
    }

    fn serialize_i128(self, number: i128) -> Result<(), WriteError> {
        self.displayed(number)
    }

    fn serialize_u8(self, number: u8) -> Result<(), WriteError> {
        self.displayed(number)
    }

    fn serialize_u16(self, number: u16) -> Result<(), WriteError> {
        self.displayed(number)
    }

    fn serialize_u32(self, number: u32) -> Result<(), WriteError> {
        self.displayed(number)
    }

    fn serialize_u64(self, number: u64) -> Result<(), WriteError> {
        self.displayed(number)
    }

    fn serialize_u128(self, number: u128) -> Result<(), WriteError> {
        self.displayed(number)
    }

    fn serialize_unit_variant(self, _name: &'static str, _index: u32, variant: &'static str) -> Result<(), WriteError> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _name: &'static str, value: &T) -> Result<(), WriteError> {
        value.serialize(self)
    }

    fn serialize_f32(self, number: f32) -> Result<(), WriteError> {
        self.float(number, f64::from(number))
    }

    fn serialize_f64(self, number: f64) -> Result<(), WriteError> {
        self.float(number, number)
    }

    fn serialize_bytes(self, _bytes: &[u8]) -> Result<(), WriteError> {
        no_string()
    }

    fn serialize_none(self) -> Result<(), WriteError> {
        no_string()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), WriteError> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), WriteError> {
        no_string()
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<(), WriteError> {
        no_string()
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(self, _name: &'static str, _index: u32, _variant: &'static str, _value: &T) -> Result<(), WriteError> {
        no_string()
    }

    fn serialize_seq(self, _len: Option<usize>) -> Result<Impossible<(), WriteError>, WriteError> {
        no_string()
    }

    fn serialize_tuple(self, _len: usize) -> Result<Impossible<(), WriteError>, WriteError> {
        no_string()
    }

    fn serialize_tuple_struct(self, _name: &'static str, _len: usize) -> Result<Impossible<(), WriteError>, WriteError> {
        no_string()
    }

    fn serialize_tuple_variant(self, _name: &'static str, _index: u32, _variant: &'static str, _len: usize) -> Result<Impossible<(), WriteError>, WriteError> {
        no_string()
    }

    fn serialize_map(self, _len: Option<usize>) -> Result<Impossible<(), WriteError>, WriteError> {
        no_string()
    }

    fn serialize_struct(self, _name: &'static str, _len: usize) -> Result<Impossible<(), WriteError>, WriteError> {
        no_string()
    }

    fn serialize_struct_variant(self, _name: &'static str, _index: u32, _variant: &'static str, _len: usize) -> Result<Impossible<(), WriteError>, WriteError> {
        no_string()
    }
}
