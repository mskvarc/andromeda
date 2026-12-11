//! One JSON value held as its text, shared.
//!
//! JSON the broker passes on without reading it (a stored jsonb piece, a
//! notification body written once for every transport, a rendered fragment,
//! a captured `@context`) is held as the text it was written as. The text is
//! validated once, where it enters: text a PostgreSQL `json` or `jsonb`
//! column hands back was validated by the server, and text the JSON writer
//! wrote is valid by construction. A clone shares the text. Text handed over
//! as an owned string keeps its buffer, shared by a reference count, and is
//! never copied; text handed over borrowed is copied once.

use crate::piece::JsonPiece;
use andromeda_ngsi_ld_number::json_value::reader_tokens::{deserialize_raw_value, serialize_raw_value};
use derive_more::{Debug, Display};
use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    Serializer,
    de::{Error as DeserializeError, IgnoredAny, Visitor},
};
use std::{
    borrow::Cow,
    fmt,
    hash::{Hash, Hasher},
    sync::Arc,
};
use thiserror::Error;

/// Raw JSON text asked of a deserializer that holds no JSON text: serde's
/// buffer for a flattened struct or an untagged enum, a parsed tree.
#[derive(Debug, Error)]
#[error("raw JSON text is read only from JSON text, never through a buffering or tree deserializer")]
struct NoJsonText;

/// The text of one JSON value, written out verbatim.
///
/// Equality and hashing compare the texts, so two spellings of one value
/// differ.
#[derive(Clone, Debug, Display)]
#[debug("RawJson({:?})", _0.text())]
#[display("{}", _0.text())]
pub struct RawJson(SharedText);

/// A text shared by a reference count.
#[derive(Clone, Debug)]
enum SharedText {
    /// A borrowed text copied into one shared block.
    Copied(Arc<str>),
    /// An owned text, its buffer kept as it was handed over.
    Kept(Arc<String>),
}

impl SharedText {
    /// The text.
    fn text(&self) -> &str {
        match self {
            SharedText::Copied(text) => text,
            SharedText::Kept(text) => text,
        }
    }
}

// Hand-written: a borrowed text is copied and an owned one kept, a choice no
// derive makes.
impl From<Cow<'_, str>> for SharedText {
    fn from(text: Cow<'_, str>) -> SharedText {
        match text {
            Cow::Borrowed(text) => SharedText::Copied(Arc::from(text)),
            Cow::Owned(text) => SharedText::Kept(Arc::new(text)),
        }
    }
}

// Hand-written: two raw texts are equal when their texts are, however each
// holds its text, which a derive over the two ways of holding it would not see.
impl PartialEq for RawJson {
    fn eq(&self, other: &RawJson) -> bool {
        self.text() == other.text()
    }
}

impl Eq for RawJson {}

// Hand-written for the same reason as equality: the text alone is hashed.
impl Hash for RawJson {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.text().hash(state);
    }
}

impl RawJson {
    /// Hold `text`, checked once to be exactly one well-formed JSON value;
    /// whitespace around the value is allowed and kept.
    ///
    /// # Errors
    ///
    /// Returns the reader's error when `text` is not one well-formed JSON
    /// value.
    pub fn validated(text: String) -> Result<RawJson, sonic_rs::Error> {
        sonic_rs::from_str::<IgnoredAny>(&text)?;
        Ok(RawJson(SharedText::Kept(Arc::new(text))))
    }

    /// Hold `text`, which a JSON parser already validated as one JSON value:
    /// the text of a PostgreSQL `json` or `jsonb` column. It is not checked
    /// again; an owned text keeps its buffer, a borrowed one is copied once.
    #[must_use]
    pub fn trusted<'t>(text: impl Into<Cow<'t, str>>) -> RawJson {
        RawJson(SharedText::from(text.into()))
    }

    /// The text the JSON writer writes for `value`, written once.
    ///
    /// # Errors
    ///
    /// Returns the writer's error when `value` has no JSON form.
    pub fn of<T: Serialize + ?Sized>(value: &T) -> Result<RawJson, sonic_rs::Error> {
        sonic_rs::to_string(value).map(|text| RawJson(SharedText::Kept(Arc::new(text))))
    }

    /// The text of `piece`, copied once.
    #[must_use]
    pub fn copied(piece: JsonPiece<'_>) -> RawJson {
        RawJson(SharedText::Copied(Arc::from(piece.text())))
    }

    /// The JSON text.
    #[must_use]
    pub fn text(&self) -> &str {
        self.0.text()
    }

    /// The JSON text as UTF-8 bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.text().as_bytes()
    }

    /// The value, read in place.
    #[must_use]
    pub fn piece(&self) -> JsonPiece<'_> {
        JsonPiece::new(self.text())
    }
}

// Hand-written: the bytes are those of the shared text, which no derive
// reaches through the two ways of holding it.
impl AsRef<[u8]> for RawJson {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

// Hand-written on both halves: the text is written verbatim through the raw
// value token of the JSON writer, and read back as the JSON reader lends it,
// which no derive expresses.
impl Serialize for RawJson {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_raw_value(self.text(), serializer)
    }
}

impl<'de> Deserialize<'de> for RawJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<RawJson, D::Error> {
        deserialize_raw_value(deserializer, RawJsonVisitor)
    }
}

/// Reads the text of one value as the JSON reader lends it.
struct RawJsonVisitor;

impl<'de> Visitor<'de> for RawJsonVisitor {
    type Value = RawJson;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value as written")
    }

    fn visit_str<E: DeserializeError>(self, written: &str) -> Result<RawJson, E> {
        Ok(RawJson(SharedText::Copied(Arc::from(written))))
    }

    // Only the JSON reader lends text as written; a deserializer holding
    // anything else, such as serde's buffer for a flattened struct or an
    // untagged enum, holds no text to keep.
    fn visit_newtype_struct<D: Deserializer<'de>>(self, _deserializer: D) -> Result<RawJson, D::Error> {
        Err(D::Error::custom(NoJsonText))
    }
}

#[cfg(test)]
mod tests {
    use crate::{piece::JsonPiece, raw_json::RawJson};
    use std::{collections::HashMap, ptr};

    #[test]
    fn a_text_kept_and_a_text_copied_are_equal_and_show_alike() {
        let text = r#"{"a":[1.50,"x"]}"#;
        let kept = RawJson::trusted(text.to_owned());
        let copied = RawJson::trusted(text);
        pretty_assertions::assert_eq!(format!("{kept:?}"), format!("{copied:?}"));
        pretty_assertions::assert_eq!(format!("{kept:?}"), format!("RawJson({text:?})"));
        pretty_assertions::assert_eq!(kept, copied);
    }

    #[test]
    fn a_validated_text_is_held_as_written() {
        let raw = RawJson::validated(r#" {"b" : 1.50, "a": [1E2, -0]} "#.to_owned()).expect("one value");
        pretty_assertions::assert_eq!(raw.text(), r#" {"b" : 1.50, "a": [1E2, -0]} "#);
        pretty_assertions::assert_eq!(raw.to_string(), raw.text());
    }

    #[test]
    fn a_text_that_is_not_one_value_is_refused() {
        for text in ["", "[1,", "1 2", "{\"a\":1,}", "nul"] {
            assert!(RawJson::validated(text.to_owned()).is_err(), "{text}");
        }
    }

    #[test]
    fn a_raw_text_is_written_verbatim_alone_and_as_a_field() {
        /// A document carrying raw text as one member.
        #[derive(serde::Serialize, serde::Deserialize)]
        struct Carrier {
            /// The raw text.
            body: RawJson,
            /// A plain member after it.
            next: u8,
        }
        let raw = RawJson::trusted(r#"{"b":1.50,"a":"x\ny","c":[1E-7,18446744073709551616]}"#);
        pretty_assertions::assert_eq!(sonic_rs::to_string(&raw).ok().as_deref(), Some(raw.text()));
        let carried = sonic_rs::to_string(&Carrier { body: raw.clone(), next: 1 }).expect("a carrier");
        pretty_assertions::assert_eq!(carried, format!(r#"{{"body":{},"next":1}}"#, raw.text()));
        let read: Carrier = sonic_rs::from_str(&carried).expect("the carrier reads back");
        pretty_assertions::assert_eq!(read.body, raw);
        pretty_assertions::assert_eq!(read.next, 1);
    }

    #[test]
    fn a_raw_text_reads_back_without_the_whitespace_around_it() {
        let read: Vec<RawJson> = sonic_rs::from_str("[ 1.50 , {\"a\" : [ ] } ]").expect("two values");
        pretty_assertions::assert_eq!(read.iter().map(RawJson::text).collect::<Vec<_>>(), vec!["1.50", "{\"a\" : [ ] }"]);
    }

    #[test]
    fn a_raw_text_is_refused_through_a_buffering_deserializer() {
        /// Raw text among flattened members.
        #[derive(serde::Deserialize)]
        struct Inner {
            /// The raw text.
            body: RawJson,
        }
        /// Members flattened into an outer object.
        #[derive(serde::Deserialize)]
        struct Outer {
            /// The flattened members.
            #[serde(flatten)]
            inner: Inner,
        }
        if let Ok(read) = sonic_rs::from_str::<Outer>(r#"{"body":[1]}"#) {
            panic!("read {} through a buffer", read.inner.body);
        }
    }

    #[test]
    fn written_and_copied_texts_and_clones_share_or_equal_the_text() {
        let written = RawJson::of(&HashMap::from([("a", 1.5)])).expect("writable");
        pretty_assertions::assert_eq!(written.text(), r#"{"a":1.5}"#);
        pretty_assertions::assert_eq!(RawJson::copied(JsonPiece::new("[1, 2]")).text(), "[1, 2]");
        let clone = written.clone();
        assert!(ptr::eq(clone.text(), written.text()));
        pretty_assertions::assert_eq!(<RawJson as AsRef<[u8]>>::as_ref(&clone), br#"{"a":1.5}"#);
        pretty_assertions::assert_eq!(written.piece().member("a").map(JsonPiece::text), Some("1.5"));
    }
}
