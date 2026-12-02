//! The canonical writer driven by a value's own serialization.
//!
//! Every value serde can hand over is written as `serde_json` writes it: a
//! unit or `None` as `null`, bytes as an array of numbers, a unit variant as
//! its name, any other variant as an object of one member named after it. A
//! floating-point number no JSON number spells is refused where `serde_json`
//! writes `null`.
//! `serde_json`'s own tokens are recognised: an arbitrary-precision number
//! hands over its spelling, which is written as the number it spells, and a
//! raw value hands over its JSON text, which is written in its canonical
//! spelling.

use crate::{
    canonical_writer::{CanonicalWriter, WriteError},
    captured_text::CapturedText,
};
use andromeda_ngsi_ld_number::json_value::reader_private_members::{SERDE_JSON_PRIVATE_NUMBER_MEMBER, SERDE_JSON_PRIVATE_RAW_VALUE_MEMBER};
use serde::{
    Serialize,
    Serializer,
    ser::{SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant, SerializeTuple, SerializeTupleStruct, SerializeTupleVariant},
};

/// What closes the containers a compound value opened.
#[derive(Clone, Copy)]
enum Closing {
    /// An array.
    Array,
    /// An object.
    Object,
    /// The array of a tuple variant inside the object naming the variant.
    VariantArray,
    /// The object of a struct variant inside the object naming the variant.
    VariantObject,
    /// Nothing: `serde_json`'s arbitrary-precision number token, whose one
    /// field is the number's spelling.
    NumberToken,
    /// Nothing: `serde_json`'s raw-value token, whose one field is the JSON
    /// text of the value.
    RawToken,
}

/// A compound value being written.
pub(crate) struct Compound<'w> {
    /// The writer it is written by.
    writer: &'w mut CanonicalWriter,
    /// What closes it.
    closing: Closing,
}

impl<'w> Compound<'w> {
    /// The compound `closing` closes, opened by `writer`.
    const fn new(writer: &'w mut CanonicalWriter, closing: Closing) -> Compound<'w> {
        Compound { writer, closing }
    }

    /// Write one element of the array.
    fn element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), WriteError> {
        self.writer.element(|writer| value.serialize(writer))
    }

    /// Write the member `name` and its value `value`.
    fn member<T: Serialize + ?Sized>(&mut self, name: &str, value: &T) -> Result<(), WriteError> {
        self.writer.name(|spelled| {
            spelled.push_str(name);
            Ok(())
        })?;
        value.serialize(&mut *self.writer)
    }

    /// Close what the compound opened.
    fn close(self) {
        match self.closing {
            Closing::Array => self.writer.close_array(),
            Closing::Object => self.writer.close_object(),
            Closing::VariantArray => {
                self.writer.close_array();
                self.writer.close_object();
            }
            Closing::VariantObject => {
                self.writer.close_object();
                self.writer.close_object();
            }
            Closing::NumberToken | Closing::RawToken => {}
        }
    }
}

impl<'w> Serializer for &'w mut CanonicalWriter {
    type Error = WriteError;
    type Ok = ();
    type SerializeMap = Compound<'w>;
    type SerializeSeq = Compound<'w>;
    type SerializeStruct = Compound<'w>;
    type SerializeStructVariant = Compound<'w>;
    type SerializeTuple = Compound<'w>;
    type SerializeTupleStruct = Compound<'w>;
    type SerializeTupleVariant = Compound<'w>;

    fn serialize_bool(self, flag: bool) -> Result<(), WriteError> {
        self.boolean(flag);
        Ok(())
    }

    fn serialize_i8(self, number: i8) -> Result<(), WriteError> {
        self.integer(number)
    }

    fn serialize_i16(self, number: i16) -> Result<(), WriteError> {
        self.integer(number)
    }

    fn serialize_i32(self, number: i32) -> Result<(), WriteError> {
        self.integer(number)
    }

    fn serialize_i64(self, number: i64) -> Result<(), WriteError> {
        self.integer(number)
    }

    fn serialize_i128(self, number: i128) -> Result<(), WriteError> {
        self.integer(number)
    }

    fn serialize_u8(self, number: u8) -> Result<(), WriteError> {
        self.integer(number)
    }

    fn serialize_u16(self, number: u16) -> Result<(), WriteError> {
        self.integer(number)
    }

    fn serialize_u32(self, number: u32) -> Result<(), WriteError> {
        self.integer(number)
    }

    fn serialize_u64(self, number: u64) -> Result<(), WriteError> {
        self.integer(number)
    }

    fn serialize_u128(self, number: u128) -> Result<(), WriteError> {
        self.integer(number)
    }

    fn serialize_f32(self, number: f32) -> Result<(), WriteError> {
        self.float(number, f64::from(number))
    }

    fn serialize_f64(self, number: f64) -> Result<(), WriteError> {
        self.float(number, number)
    }

    fn serialize_char(self, character: char) -> Result<(), WriteError> {
        self.string(character.encode_utf8(&mut [0; 4]))
    }

    fn serialize_str(self, text: &str) -> Result<(), WriteError> {
        self.string(text)
    }

    fn serialize_bytes(self, bytes: &[u8]) -> Result<(), WriteError> {
        self.open_array()?;
        for byte in bytes {
            self.element(|writer| writer.integer(byte))?;
        }
        self.close_array();
        Ok(())
    }

    fn serialize_none(self) -> Result<(), WriteError> {
        self.null();
        Ok(())
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), WriteError> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), WriteError> {
        self.null();
        Ok(())
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<(), WriteError> {
        self.null();
        Ok(())
    }

    fn serialize_unit_variant(self, _name: &'static str, _index: u32, variant: &'static str) -> Result<(), WriteError> {
        self.string(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _name: &'static str, value: &T) -> Result<(), WriteError> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(self, _name: &'static str, _index: u32, variant: &'static str, value: &T) -> Result<(), WriteError> {
        self.variant(variant)?;
        value.serialize(&mut *self)?;
        self.close_object();
        Ok(())
    }

    fn serialize_seq(self, _len: Option<usize>) -> Result<Compound<'w>, WriteError> {
        self.open_array()?;
        Ok(Compound::new(self, Closing::Array))
    }

    fn serialize_tuple(self, len: usize) -> Result<Compound<'w>, WriteError> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_struct(self, _name: &'static str, len: usize) -> Result<Compound<'w>, WriteError> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_variant(self, _name: &'static str, _index: u32, variant: &'static str, _len: usize) -> Result<Compound<'w>, WriteError> {
        self.variant(variant)?;
        self.open_array()?;
        Ok(Compound::new(self, Closing::VariantArray))
    }

    fn serialize_map(self, _len: Option<usize>) -> Result<Compound<'w>, WriteError> {
        self.open_object()?;
        Ok(Compound::new(self, Closing::Object))
    }

    fn serialize_struct(self, name: &'static str, _len: usize) -> Result<Compound<'w>, WriteError> {
        if name == SERDE_JSON_PRIVATE_NUMBER_MEMBER {
            return Ok(Compound::new(self, Closing::NumberToken));
        }
        if name == SERDE_JSON_PRIVATE_RAW_VALUE_MEMBER {
            return Ok(Compound::new(self, Closing::RawToken));
        }
        self.open_object()?;
        Ok(Compound::new(self, Closing::Object))
    }

    fn serialize_struct_variant(self, _name: &'static str, _index: u32, variant: &'static str, _len: usize) -> Result<Compound<'w>, WriteError> {
        self.variant(variant)?;
        self.open_object()?;
        Ok(Compound::new(self, Closing::VariantObject))
    }
}

impl SerializeSeq for Compound<'_> {
    type Error = WriteError;
    type Ok = ();

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), WriteError> {
        self.element(value)
    }

    fn end(self) -> Result<(), WriteError> {
        self.close();
        Ok(())
    }
}

impl SerializeTuple for Compound<'_> {
    type Error = WriteError;
    type Ok = ();

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), WriteError> {
        self.element(value)
    }

    fn end(self) -> Result<(), WriteError> {
        self.close();
        Ok(())
    }
}

impl SerializeTupleStruct for Compound<'_> {
    type Error = WriteError;
    type Ok = ();

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), WriteError> {
        self.element(value)
    }

    fn end(self) -> Result<(), WriteError> {
        self.close();
        Ok(())
    }
}

impl SerializeTupleVariant for Compound<'_> {
    type Error = WriteError;
    type Ok = ();

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), WriteError> {
        self.element(value)
    }

    fn end(self) -> Result<(), WriteError> {
        self.close();
        Ok(())
    }
}

impl SerializeMap for Compound<'_> {
    type Error = WriteError;
    type Ok = ();

    fn serialize_key<T: Serialize + ?Sized>(&mut self, name: &T) -> Result<(), WriteError> {
        self.writer.name(|spelled| name.serialize(CapturedText(spelled)))
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), WriteError> {
        value.serialize(&mut *self.writer)
    }

    fn end(self) -> Result<(), WriteError> {
        self.close();
        Ok(())
    }
}

impl SerializeStruct for Compound<'_> {
    type Error = WriteError;
    type Ok = ();

    fn serialize_field<T: Serialize + ?Sized>(&mut self, name: &'static str, value: &T) -> Result<(), WriteError> {
        match self.closing {
            Closing::NumberToken => self.writer.number(|text| value.serialize(CapturedText(text))),
            Closing::RawToken => {
                let mut text = String::new();
                value.serialize(CapturedText(&mut text))?;
                self.writer.raw(&text)
            }
            Closing::Array | Closing::Object | Closing::VariantArray | Closing::VariantObject => self.member(name, value),
        }
    }

    fn end(self) -> Result<(), WriteError> {
        self.close();
        Ok(())
    }
}

impl SerializeStructVariant for Compound<'_> {
    type Error = WriteError;
    type Ok = ();

    fn serialize_field<T: Serialize + ?Sized>(&mut self, name: &'static str, value: &T) -> Result<(), WriteError> {
        self.member(name, value)
    }

    fn end(self) -> Result<(), WriteError> {
        self.close();
        Ok(())
    }
}
