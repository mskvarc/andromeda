//! Recording a `coordinates` member onto a tape as a deserializer hands it
//! over.
//!
//! The JSON reader hands the member over as written, so every number is read
//! from its spelling; any other deserializer hands it over value by value, and
//! each value is recorded as it comes.

use crate::coordinate_tape::CoordinateTape;
use andromeda_ngsi_ld_number::{
    JsonNumber,
    json_value::{json_error_text::JsonErrorText, reader_tokens::deserialize_raw_value},
};
use serde::de::{DeserializeSeed, Deserializer, Error as DeserializeError, IgnoredAny, MapAccess, SeqAccess, Visitor};
use sonic_rs::{JsonNumberTrait, Number};
use std::fmt;

/// Records one value read from a deserializer, and everything below it, onto
/// a tape.
#[derive(Debug)]
pub(crate) struct CoordinateTapeSeed<'t> {
    /// The tape the value is recorded onto.
    tape: &'t mut CoordinateTape,
}

impl CoordinateTapeSeed<'_> {
    /// A seed recording onto `tape`.
    pub(crate) const fn new(tape: &mut CoordinateTape) -> CoordinateTapeSeed<'_> {
        CoordinateTapeSeed { tape }
    }

    /// Record `text`, the validated text of the value.
    fn written<E: DeserializeError>(self, text: &str) -> Result<(), E> {
        self.tape.record_written(text).map_err(|error| E::custom(JsonErrorText::new(&error)))
    }
}

impl<'de> DeserializeSeed<'de> for CoordinateTapeSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserialize_raw_value(deserializer, self)
    }
}

impl<'de> Visitor<'de> for CoordinateTapeSeed<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("GeoJSON coordinates")
    }

    fn visit_borrowed_str<E: DeserializeError>(self, text: &'de str) -> Result<(), E> {
        self.written(text)
    }

    fn visit_str<E: DeserializeError>(self, text: &str) -> Result<(), E> {
        self.written(text)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(ValueRecording { tape: self.tape })
    }
}

/// Records one value handed over value by value, by a deserializer that does
/// not hand JSON text over as written.
#[derive(Debug)]
pub(crate) struct ValueRecording<'t> {
    /// The tape the value is recorded onto.
    tape: &'t mut CoordinateTape,
}

impl ValueRecording<'_> {
    /// A recording onto `tape`.
    pub(crate) const fn new(tape: &mut CoordinateTape) -> ValueRecording<'_> {
        ValueRecording { tape }
    }
}

impl<'de> DeserializeSeed<'de> for ValueRecording<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ValueRecording<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("GeoJSON coordinates")
    }

    fn visit_bool<E: DeserializeError>(self, _value: bool) -> Result<(), E> {
        self.tape.other();
        Ok(())
    }

    fn visit_i64<E: DeserializeError>(self, value: i64) -> Result<(), E> {
        self.tape.number(Number::from(value).as_f64());
        Ok(())
    }

    fn visit_u64<E: DeserializeError>(self, value: u64) -> Result<(), E> {
        self.tape.number(Number::from(value).as_f64());
        Ok(())
    }

    fn visit_i128<E: DeserializeError>(self, value: i128) -> Result<(), E> {
        self.tape.number(JsonNumber::from(value).nearest_f64());
        Ok(())
    }

    fn visit_u128<E: DeserializeError>(self, value: u128) -> Result<(), E> {
        self.tape.number(JsonNumber::from(value).nearest_f64());
        Ok(())
    }

    fn visit_f64<E: DeserializeError>(self, value: f64) -> Result<(), E> {
        self.tape.number(Some(value));
        Ok(())
    }

    fn visit_str<E: DeserializeError>(self, _value: &str) -> Result<(), E> {
        self.tape.other();
        Ok(())
    }

    fn visit_unit<E: DeserializeError>(self) -> Result<(), E> {
        self.tape.other();
        Ok(())
    }

    fn visit_none<E: DeserializeError>(self) -> Result<(), E> {
        self.tape.other();
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<(), A::Error> {
        self.tape.open();
        while items.next_element_seed(ValueRecording { tape: &mut *self.tape })?.is_some() {}
        self.tape.close();
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<(), A::Error> {
        while members.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        self.tape.other();
        Ok(())
    }
}
