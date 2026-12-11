//! A member value held as the text it is written as, while the members around
//! it are read.
//!
//! The JSON reader lends the text of a value written without an escape as a
//! slice of the body, which the value is held as. A value written with an
//! escape is lent only for the one call that reads it, so it is held as a copy
//! of its text, and read back without lending, as a value living shorter than
//! the body is.

use crate::{
    aliased_deserializer::unlent_text::UnlentText,
    container_terms::{MapValues, map_values},
};
use andromeda_json_literal::{piece::JsonPiece, raw_json::RawJson};
use andromeda_ngsi_ld_number::json_value::reader_tokens::deserialize_raw_value;
use serde::de::{DeserializeSeed, Deserializer, Error as DeserializeError, Visitor};
use sonic_rs::Deserializer as JsonReader;
use std::{borrow::Cow, fmt};
use thiserror::Error;

/// The text of one member value, held.
#[derive(Debug, Clone)]
pub(crate) enum HeldText<'de> {
    /// A slice of the body being read.
    Lent(JsonPiece<'de>),
    /// A copy of a value the reader lent for one call only.
    Copied(RawJson),
}

/// A value under a map container, read without it.
pub(crate) enum UncontainedMap<'de> {
    /// The value as written, or the value under the one key of a map of one.
    One(HeldText<'de>),
    /// The values of a map of several keys, the elements of one array.
    Several(Vec<HeldText<'de>>),
}

impl<'de> HeldText<'de> {
    /// The value, read in place.
    pub(crate) fn piece(&self) -> JsonPiece<'_> {
        match self {
            HeldText::Lent(piece) => *piece,
            HeldText::Copied(text) => text.piece(),
        }
    }

    /// The members of the object the value is, in written order, each held as
    /// the value is.
    pub(crate) fn members(&self) -> Option<Vec<(Cow<'de, str>, HeldText<'de>)>> {
        match self {
            HeldText::Lent(piece) => Some(piece.members()?.into_iter().map(|(name, value)| (name, HeldText::Lent(value))).collect()),
            HeldText::Copied(text) => Some(
                text.piece()
                    .members()?
                    .into_iter()
                    .map(|(name, value)| (Cow::Owned(name.into_owned()), HeldText::Copied(RawJson::copied(value))))
                    .collect(),
            ),
        }
    }

    /// The one element of the array the value is, when it holds exactly one.
    pub(crate) fn single_element(&self) -> Option<HeldText<'de>> {
        match self {
            HeldText::Lent(piece) => single_element(*piece).map(HeldText::Lent),
            HeldText::Copied(text) => single_element(text.piece()).map(|element| HeldText::Copied(RawJson::copied(element))),
        }
    }

    /// The value, written under a term with a map container, read as
    /// [`map_values`] reads it.
    pub(crate) fn map_values(self) -> UncontainedMap<'de> {
        match &self {
            HeldText::Lent(piece) => match map_values(*piece) {
                MapValues::AsWritten(_) => UncontainedMap::One(self),
                MapValues::One(value) => UncontainedMap::One(HeldText::Lent(value)),
                MapValues::Several(values) => UncontainedMap::Several(values.into_iter().map(HeldText::Lent).collect()),
            },
            HeldText::Copied(text) => match map_values(text.piece()) {
                MapValues::AsWritten(_) => UncontainedMap::One(self.clone()),
                MapValues::One(value) => UncontainedMap::One(HeldText::Copied(RawJson::copied(value))),
                MapValues::Several(values) => UncontainedMap::Several(values.into_iter().map(|value| HeldText::Copied(RawJson::copied(value))).collect()),
            },
        }
    }

    /// The value `seed` decodes from the held text.
    ///
    /// # Errors
    ///
    /// Returns the reader's error, or the seed's.
    pub(crate) fn deserialized_by<S: DeserializeSeed<'de>>(&self, seed: S) -> Result<S::Value, sonic_rs::Error> {
        match self {
            HeldText::Lent(piece) => seed.deserialize(&mut JsonReader::from_str(piece.text())),
            HeldText::Copied(text) => seed.deserialize(UnlentText::new(&mut JsonReader::from_str(text.text()))),
        }
    }
}

/// The one element of the array `piece` is, when it holds exactly one.
fn single_element(piece: JsonPiece<'_>) -> Option<JsonPiece<'_>> {
    let mut elements = piece.elements()?;
    if elements.len() == 1 { elements.pop() } else { None }
}

/// A member value asked of a deserializer that holds no JSON text.
#[derive(Debug, Error)]
#[error("a member value is held only from JSON text")]
struct NoJsonText;

/// Holds the next value of the JSON reader as the text it is written as.
pub(crate) struct HoldSeed;

impl<'de> DeserializeSeed<'de> for HoldSeed {
    type Value = HeldText<'de>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<HeldText<'de>, D::Error> {
        deserialize_raw_value(deserializer, self)
    }
}

impl<'de> Visitor<'de> for HoldSeed {
    type Value = HeldText<'de>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value as written")
    }

    fn visit_borrowed_str<E: DeserializeError>(self, written: &'de str) -> Result<HeldText<'de>, E> {
        Ok(HeldText::Lent(JsonPiece::new(written)))
    }

    fn visit_str<E: DeserializeError>(self, written: &str) -> Result<HeldText<'de>, E> {
        Ok(HeldText::Copied(RawJson::trusted(written)))
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, _deserializer: D) -> Result<HeldText<'de>, D::Error> {
        Err(D::Error::custom(NoJsonText))
    }
}

#[cfg(test)]
mod tests {
    use crate::aliased_deserializer::held_text::{HeldText, HoldSeed, UncontainedMap};
    use andromeda_json_literal::{piece::JsonPiece, raw_json::RawJson};
    use serde::{
        Deserializer,
        de::{DeserializeSeed, MapAccess, Visitor},
    };
    use std::{fmt, marker::PhantomData};

    /// The values of the members of an object, held.
    struct HeldMembers;

    impl<'de> Visitor<'de> for HeldMembers {
        type Value = Vec<HeldText<'de>>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<Vec<HeldText<'de>>, A::Error> {
            let mut held = Vec::new();
            while members.next_key::<String>()?.is_some() {
                held.push(members.next_value_seed(HoldSeed)?);
            }
            Ok(held)
        }
    }

    /// The held values of the members of the object `text`.
    fn held(text: &str) -> Vec<HeldText<'_>> {
        let mut reader = sonic_rs::Deserializer::from_str(text);
        Deserializer::deserialize_map(&mut reader, HeldMembers).expect("an object")
    }

    #[test]
    fn a_container_or_a_plain_string_is_lent_and_a_string_with_an_escape_is_copied() {
        let values = held(r#"{"a": {"k": [1, 2]}, "b": "x\ty"}"#);
        assert!(matches!(values.first(), Some(HeldText::Lent(piece)) if piece.text() == r#"{"k": [1, 2]}"#));
        assert!(matches!(values.get(1), Some(HeldText::Copied(text)) if text.text() == r#""x\ty""#));
    }

    #[test]
    fn a_copied_value_reads_its_members_elements_and_map_values_as_a_lent_one_does() {
        let text = r#"{"a": ["x"], "b": [1, 2]}"#;
        for value in [HeldText::Lent(JsonPiece::new(text)), HeldText::Copied(RawJson::trusted(text))] {
            let names: Vec<String> = value.members().expect("an object").into_iter().map(|(name, _)| name.into_owned()).collect();
            pretty_assertions::assert_eq!(names, ["a", "b"]);
            let first = value
                .members()
                .and_then(|members| members.into_iter().next())
                .map(|(_, value)| value)
                .expect("a member");
            assert!(first.single_element().is_some_and(|element| element.piece().text() == r#""x""#));
            let UncontainedMap::Several(several) = value.map_values() else {
                panic!("a map of several keys");
            };
            let read: Vec<String> = several
                .iter()
                .map(|element| element.deserialized_by(PhantomData::<sonic_rs::Value>).expect("a value").to_string())
                .collect();
            pretty_assertions::assert_eq!(read, [r#""x""#, "1", "2"]);
        }
    }

    #[test]
    fn a_held_value_is_decoded_by_a_seed() {
        let values = held(r#"{"a": "plain", "b": "tab\there"}"#);
        let decoded: Vec<String> = values
            .iter()
            .map(|value| value.deserialized_by(PhantomData::<String>).expect("a string"))
            .collect();
        pretty_assertions::assert_eq!(decoded, ["plain", "tab\there"]);
        assert!(HoldSeed.deserialize(&mut sonic_rs::Deserializer::from_str("[1]")).is_ok());
    }
}
