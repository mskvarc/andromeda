//! One JSON value read in place from its text: a literal, a value nested in
//! one, or a value of the text a request or a peer sent.
//!
//! A piece is a slice of JSON text; looking inside it parses only the level
//! asked for, and every nested value stays a slice of the same text, escapes
//! or not. Nothing here builds a tree.

use crate::{JsonLiteral, admission::JsonLiteralError, named_members::NamedMembers};
use andromeda_ngsi_ld_number::{
    JsonNumber,
    json_value::{
        json_text::json_text,
        json_tokens::JsonTokens,
        reader_tokens::{deserialize_raw_value, serialize_raw_value},
    },
};
use serde::{
    Serialize,
    Serializer,
    de::{Deserialize, DeserializeSeed, Deserializer, Error as DeserializeError, MapAccess, SeqAccess, Visitor},
};
use sonic_rs::Deserializer as JsonReader;
use std::{borrow::Cow, fmt, str, str::FromStr};
use thiserror::Error;

/// What kind of JSON value a piece is (IETF RFC 8259 section 3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JsonKind {
    /// `null`.
    Null,
    /// `true` or `false`.
    Boolean,
    /// A number.
    Number,
    /// A string.
    String,
    /// An array.
    Array,
    /// An object.
    Object,
}

/// One JSON value read in place: a literal, a value nested in one, or a value
/// of a JSON text the broker received.
#[derive(Clone, Copy, Debug)]
pub struct JsonPiece<'a>(&'a str);

impl<'a> JsonPiece<'a> {
    /// The piece `text`, the text of one JSON value already validated: read
    /// by the JSON reader, stored by PostgreSQL, or written by this crate.
    /// Looking inside text that is no JSON gives `None` or an error.
    #[must_use]
    pub const fn new(text: &'a str) -> JsonPiece<'a> {
        JsonPiece(text)
    }

    /// The one JSON value the bytes `text` hold, read in place without the
    /// whitespace around it.
    ///
    /// The bytes are checked to be UTF-8 as a whole first: the reader checks
    /// the text of a value it passes over for its grammar alone.
    ///
    /// # Errors
    ///
    /// Returns the reader's error when `text` is not UTF-8 or not exactly one
    /// well-formed JSON value.
    pub fn read(text: &'a [u8]) -> Result<JsonPiece<'a>, sonic_rs::Error> {
        json_text(text).and_then(JsonPiece::read_str)
    }

    /// The one JSON value `text` holds, read in place without the whitespace
    /// around it.
    ///
    /// # Errors
    ///
    /// Returns the reader's error when `text` is not exactly one well-formed
    /// JSON value.
    pub fn read_str(text: &'a str) -> Result<JsonPiece<'a>, sonic_rs::Error> {
        let mut reader = JsonReader::from_str(text);
        let piece = JsonPiece::seed(text).deserialize(&mut reader)?;
        reader.end()?;
        Ok(piece)
    }

    /// A seed reading one value of a JSON reader over `text` as a piece
    /// borrowed from `text`.
    #[must_use]
    pub const fn seed(text: &'a str) -> PieceSeed<'a> {
        PieceSeed { text }
    }

    /// The JSON text of the piece.
    #[must_use]
    pub const fn text(self) -> &'a str {
        self.0
    }

    /// What kind of value the piece is, told by its first character.
    #[must_use]
    pub fn kind(self) -> JsonKind {
        match self.text().trim_start().as_bytes().first() {
            Some(b'n') => JsonKind::Null,
            Some(b't' | b'f') => JsonKind::Boolean,
            Some(b'"') => JsonKind::String,
            Some(b'[') => JsonKind::Array,
            Some(b'{') => JsonKind::Object,
            Some(_) | None => JsonKind::Number,
        }
    }

    /// The string the piece is, unescaped.
    #[must_use]
    pub fn as_str(self) -> Option<Cow<'a, str>> {
        match self.kind() {
            JsonKind::String => self.string().ok(),
            JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::Array | JsonKind::Object => None,
        }
    }

    /// The string the piece is, unescaped.
    ///
    /// # Errors
    ///
    /// Returns the reader's error when the piece is not a string.
    pub(crate) fn string(self) -> Result<Cow<'a, str>, sonic_rs::Error> {
        sonic_rs::from_str::<JsonString<'a>>(self.text()).map(|text| text.0)
    }

    /// The number the piece is.
    #[must_use]
    pub fn as_number(self) -> Option<JsonNumber> {
        match self.kind() {
            JsonKind::Number => JsonNumber::from_str(self.text().trim()).ok(),
            JsonKind::Null | JsonKind::Boolean | JsonKind::String | JsonKind::Array | JsonKind::Object => None,
        }
    }

    /// The boolean the piece is.
    #[must_use]
    pub fn as_bool(self) -> Option<bool> {
        match self.kind() {
            JsonKind::Boolean => Some(self.text().trim() == "true"),
            JsonKind::Null | JsonKind::Number | JsonKind::String | JsonKind::Array | JsonKind::Object => None,
        }
    }

    /// The elements of the array the piece is, in order.
    #[must_use]
    pub fn elements(self) -> Option<Vec<JsonPiece<'a>>> {
        match self.kind() {
            JsonKind::Array => self.array_elements().ok(),
            JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::String | JsonKind::Object => None,
        }
    }

    /// The elements of the array the piece is, in order, each checked to be
    /// JSON as it is read.
    ///
    /// # Errors
    ///
    /// Returns the reader's error when the piece is not an array or its text
    /// stops being JSON.
    pub fn array_elements(self) -> Result<Vec<JsonPiece<'a>>, sonic_rs::Error> {
        let mut reader = JsonReader::from_str(self.text());
        let elements = Deserializer::deserialize_seq(&mut reader, ElementsVisitor { text: self.text() })?;
        reader.end()?;
        Ok(elements)
    }

    /// The members of the object the piece is, in written order.
    #[must_use]
    pub fn members(self) -> Option<Vec<(Cow<'a, str>, JsonPiece<'a>)>> {
        match self.kind() {
            JsonKind::Object => self.object_members().ok(),
            JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::String | JsonKind::Array => None,
        }
    }

    /// The members of the object the piece is, in written order.
    ///
    /// # Errors
    ///
    /// Returns the reader's error when the piece is not an object.
    pub(crate) fn object_members(self) -> Result<Vec<(Cow<'a, str>, JsonPiece<'a>)>, sonic_rs::Error> {
        let mut reader = JsonReader::from_str(self.text());
        let members = Deserializer::deserialize_map(&mut reader, MembersVisitor { text: self.text() })?;
        reader.end()?;
        Ok(members)
    }

    /// The member of the object the piece is named `name`; of a name written
    /// twice in text no literal admitted, the last, as a parsed object keeps
    /// it.
    #[must_use]
    pub fn member(self, name: &str) -> Option<JsonPiece<'a>> {
        let [found] = self.members_named([name])?;
        found
    }

    /// The members of the object the piece is named by each of `names`, found
    /// in one pass over the object; of a name written twice, the last, as
    /// [`JsonPiece::member`] finds it. `None` when the piece is not an object
    /// or its text stops being JSON.
    #[must_use]
    pub fn members_named<const N: usize>(self, names: [&str; N]) -> Option<[Option<JsonPiece<'a>>; N]> {
        match self.kind() {
            JsonKind::Object => {
                let mut reader = JsonReader::from_str(self.text());
                let found = Deserializer::deserialize_map(&mut reader, NamedMembers::new(self.text(), names)).ok()?;
                reader.end().ok().map(|()| found)
            }
            JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::String | JsonKind::Array => None,
        }
    }

    /// The member named `name` among the `members` an object's
    /// [`JsonPiece::members`] read; of a name written twice, the last, as
    /// [`JsonPiece::member`] reads it.
    #[must_use]
    pub fn member_among(members: &[(Cow<'a, str>, JsonPiece<'a>)], name: &str) -> Option<JsonPiece<'a>> {
        members.iter().rev().find_map(|(key, value)| (key == name).then_some(*value))
    }

    /// The value the member path `names` leads to from this piece, each name
    /// stepping into a member of an object.
    #[must_use]
    pub fn member_path<'n, I: IntoIterator<Item = &'n str>>(self, names: I) -> Option<JsonPiece<'a>> {
        names.into_iter().try_fold(self, JsonPiece::member)
    }

    /// How many containers deep the piece nests: none for a scalar, and one
    /// more than its deepest element or member for an array or an object.
    ///
    /// The containers are counted in one pass over the piece's tokens. Text
    /// that is no JSON counts the containers open where it stops being JSON,
    /// and a piece nesting past
    /// [`JSON_NESTING_LIMIT`](andromeda_ngsi_ld_number::json_value::JSON_NESTING_LIMIT),
    /// which no literal does, counts as that limit.
    #[must_use]
    pub fn levels(self) -> usize {
        let mut tokens = JsonTokens::of_text(self.text());
        let mut deepest = 0;
        while let Ok(Some(_)) = tokens.next_token() {
            deepest = deepest.max(tokens.depth());
        }
        deepest
    }

    /// The piece as a literal of its own, admitted as every literal is.
    ///
    /// # Errors
    ///
    /// Returns [`JsonLiteralError`] for a piece of text no literal holds: a
    /// member named twice in one object, a number outside the supported
    /// range, or nesting deeper than the broker admits.
    pub fn to_literal(self) -> Result<JsonLiteral, JsonLiteralError> {
        JsonLiteral::admit_raw(self)
    }
}

// Hand-written: a piece is written as the JSON text it is, verbatim, which no
// derive over a borrowed slice expresses.
impl Serialize for JsonPiece<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_raw_value(self.0, serializer)
    }
}

/// The part of `text` that `written`, a slice a JSON reader over `text` handed
/// over, is; `None` for a slice of any other text.
fn slice_of<'a>(text: &'a str, written: &str) -> Option<&'a str> {
    let start = written.as_ptr().addr().checked_sub(text.as_ptr().addr())?;
    let slice = text.get(start..start.checked_add(written.len())?)?;
    (slice.as_ptr() == written.as_ptr()).then_some(slice)
}

/// A value handed over that is no slice of the text a piece borrows from.
#[derive(Debug, Error)]
#[error("the value is not read from the text the piece borrows from")]
struct ForeignText;

/// Reads one value of a JSON reader over `text` as a piece borrowed from
/// `text`, whether or not the value is written with an escape.
#[derive(Clone, Copy, Debug)]
pub struct PieceSeed<'a> {
    /// The text the reader reads.
    text: &'a str,
}

impl PieceSeed<'_> {
    /// The refusal of a value that is no slice of the text.
    fn foreign<E: DeserializeError>() -> E {
        E::custom(ForeignText)
    }
}

impl<'de, 'a> DeserializeSeed<'de> for PieceSeed<'a> {
    type Value = JsonPiece<'a>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<JsonPiece<'a>, D::Error> {
        deserialize_raw_value(deserializer, self)
    }
}

impl<'a> Visitor<'_> for PieceSeed<'a> {
    type Value = JsonPiece<'a>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value as written")
    }

    fn visit_str<E: DeserializeError>(self, written: &str) -> Result<JsonPiece<'a>, E> {
        slice_of(self.text, written).map(JsonPiece).ok_or_else(PieceSeed::foreign)
    }
}

/// Reads the elements of one array as pieces of `text`.
struct ElementsVisitor<'a> {
    /// The text the reader reads.
    text: &'a str,
}

impl<'a> Visitor<'a> for ElementsVisitor<'a> {
    type Value = Vec<JsonPiece<'a>>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON array")
    }

    fn visit_seq<A: SeqAccess<'a>>(self, mut items: A) -> Result<Vec<JsonPiece<'a>>, A::Error> {
        let mut elements = Vec::with_capacity(items.size_hint().unwrap_or(0));
        while let Some(element) = items.next_element_seed(JsonPiece::seed(self.text))? {
            elements.push(element);
        }
        Ok(elements)
    }
}

/// A JSON string read without copying it when it carries no escape.
#[derive(Debug)]
pub struct JsonString<'a>(pub Cow<'a, str>);

impl<'de> Deserialize<'de> for JsonString<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<JsonString<'de>, D::Error> {
        deserializer.deserialize_str(JsonStringVisitor)
    }
}

/// Reads one string, borrowed from the text when it can be.
#[derive(Debug)]
struct JsonStringVisitor;

impl<'de> Visitor<'de> for JsonStringVisitor {
    type Value = JsonString<'de>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON string")
    }

    fn visit_borrowed_str<E: DeserializeError>(self, text: &'de str) -> Result<JsonString<'de>, E> {
        Ok(JsonString(Cow::Borrowed(text)))
    }

    fn visit_str<E: DeserializeError>(self, text: &str) -> Result<JsonString<'de>, E> {
        Ok(JsonString(Cow::Owned(text.to_owned())))
    }

    fn visit_string<E: DeserializeError>(self, text: String) -> Result<JsonString<'de>, E> {
        Ok(JsonString(Cow::Owned(text)))
    }
}

/// Reads the members of one object of `text` in written order, each value a
/// piece of `text`.
struct MembersVisitor<'a> {
    /// The text the reader reads.
    text: &'a str,
}

impl<'a> Visitor<'a> for MembersVisitor<'a> {
    type Value = Vec<(Cow<'a, str>, JsonPiece<'a>)>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'a>>(self, mut map: A) -> Result<Vec<(Cow<'a, str>, JsonPiece<'a>)>, A::Error> {
        let mut members = Vec::with_capacity(map.size_hint().unwrap_or(0));
        while let Some(JsonString(name)) = map.next_key::<JsonString<'a>>()? {
            let value = map.next_value_seed(JsonPiece::seed(self.text))?;
            members.push((name, value));
        }
        Ok(members)
    }
}
