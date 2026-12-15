//! The members of a registration geometry handed on to the geometry reader,
//! with the members that make the object a value object read on the way.
//!
//! A clause 4.7.2 string may be written as a value object, `{"@value": ...}`,
//! and JSON-LD 1.1 section 9.5 makes any object holding `@value` one, whatever
//! else it holds. A registration's geometry is read straight from the
//! deserializer, member by member, so whether the object holds `@value` is
//! known only once it ends. Each member is handed on to the geometry reader as
//! it comes, and to the [`ValueObjectReading`] every holder of an object hands
//! its members to: a member whose text decides the reading (`@value`,
//! `@language`, `@direction`) with its text, any other by its name alone. The
//! geometry reader takes such a member, a JSON-LD keyword, by its name and
//! passes over its value, so the value reaches the reader as nothing once it
//! is read here.

use andromeda_json_literal::piece::JsonString;
use andromeda_ngsi_ld_representation::string_literal::ValueObjectReading;
use serde::de::{
    DeserializeSeed,
    Deserializer,
    Error as DeserializeError,
    IgnoredAny,
    MapAccess,
    SeqAccess,
    Visitor,
    value::{BorrowedStrDeserializer, StrDeserializer, UnitDeserializer},
};
use std::{borrow::Cow, fmt};

/// The members of one object, handed on as they are read and watched for a
/// value object.
pub(crate) struct ValueObjectWatch<'w, 'de, A> {
    /// The object's members as written.
    members: A,
    /// The reading the members are handed to.
    reading: &'w mut ValueObjectReading<'de>,
    /// The name of the member whose value comes next, when its text decides
    /// the reading.
    pending: Option<Cow<'de, str>>,
}

impl<'w, 'de, A> ValueObjectWatch<'w, 'de, A> {
    /// Hand `members` on, each handed to `reading` too.
    pub(crate) const fn new(members: A, reading: &'w mut ValueObjectReading<'de>) -> ValueObjectWatch<'w, 'de, A> {
        ValueObjectWatch {
            members,
            reading,
            pending: None,
        }
    }
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for ValueObjectWatch<'_, 'de, A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error> {
        let Some(JsonString(name)) = self.members.next_key::<JsonString<'de>>()? else {
            return Ok(None);
        };
        let key = match &name {
            Cow::Borrowed(name) => seed.deserialize(BorrowedStrDeserializer::new(name))?,
            Cow::Owned(name) => seed.deserialize(StrDeserializer::new(name))?,
        };
        if ValueObjectReading::reads_text_of(&name) {
            self.pending = Some(name);
        } else {
            self.reading.read(name, None);
        }
        Ok(Some(key))
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, A::Error> {
        let Some(name) = self.pending.take() else {
            return self.members.next_value_seed(seed);
        };
        let text = self.members.next_value_seed(MemberText)?;
        self.reading.read(name, text);
        seed.deserialize(UnitDeserializer::new())
    }
}

/// Reads a member's value as the string it is, or as none when it is no
/// string.
struct MemberText;

impl<'de> DeserializeSeed<'de> for MemberText {
    type Value = Option<Cow<'de, str>>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<Cow<'de, str>>, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for MemberText {
    type Value = Option<Cow<'de, str>>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_borrowed_str<E: DeserializeError>(self, text: &'de str) -> Result<Option<Cow<'de, str>>, E> {
        Ok(Some(Cow::Borrowed(text)))
    }

    fn visit_str<E: DeserializeError>(self, text: &str) -> Result<Option<Cow<'de, str>>, E> {
        Ok(Some(Cow::Owned(text.to_owned())))
    }

    fn visit_string<E: DeserializeError>(self, text: String) -> Result<Option<Cow<'de, str>>, E> {
        Ok(Some(Cow::Owned(text)))
    }

    fn visit_bool<E: DeserializeError>(self, _value: bool) -> Result<Option<Cow<'de, str>>, E> {
        Ok(None)
    }

    fn visit_i64<E: DeserializeError>(self, _value: i64) -> Result<Option<Cow<'de, str>>, E> {
        Ok(None)
    }

    fn visit_u64<E: DeserializeError>(self, _value: u64) -> Result<Option<Cow<'de, str>>, E> {
        Ok(None)
    }

    fn visit_f64<E: DeserializeError>(self, _value: f64) -> Result<Option<Cow<'de, str>>, E> {
        Ok(None)
    }

    fn visit_unit<E: DeserializeError>(self) -> Result<Option<Cow<'de, str>>, E> {
        Ok(None)
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut items: S) -> Result<Option<Cow<'de, str>>, S::Error> {
        while items.next_element::<IgnoredAny>()?.is_some() {}
        Ok(None)
    }

    fn visit_map<M: MapAccess<'de>>(self, mut members: M) -> Result<Option<Cow<'de, str>>, M::Error> {
        while members.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(None)
    }
}
