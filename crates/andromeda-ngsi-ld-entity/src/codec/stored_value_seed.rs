//! The seeds reading the stored array of a Property's several values: each
//! element an expanded value, or the bare scalar a plain value object is
//! stored as.

use crate::codec::{
    decode_context::DecodeContext,
    element::{Decoded, ElementSeed},
    raw_scalar::RawScalar,
};
use andromeda_json_literal::piece::JsonPiece;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_number::json_value::json_error_text::JsonErrorText;
use serde::{
    Deserializer,
    de::{DeserializeSeed, Error, SeqAccess, Visitor},
};
use std::{borrow::Cow, fmt};

/// Reads the stored array of a Property's values.
#[derive(Clone, Copy)]
pub(crate) struct StoredValuesSeed<'c> {
    /// Where a refusal is recorded.
    pub(crate) context: &'c DecodeContext,
    /// The attribute, named in a refusal.
    pub(crate) attribute: &'c AttributeName,
    /// The stored text the array is read from, which each element is
    /// borrowed from.
    pub(crate) text: &'c str,
}

impl<'de> DeserializeSeed<'de> for StoredValuesSeed<'_> {
    type Value = Vec<Decoded>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Vec<Decoded>, D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for StoredValuesSeed<'_> {
    type Value = Vec<Decoded>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an array of stored values")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<Decoded>, A::Error> {
        let mut elements = Vec::with_capacity(seq.size_hint().unwrap_or(1));
        while let Some(element) = seq.next_element_seed(StoredElementSeed {
            context: self.context,
            attribute: self.attribute,
            text: self.text,
        })? {
            elements.push(element);
        }
        Ok(elements)
    }
}

/// Reads one stored value of a Property: an expanded element, or the bare
/// scalar a plain value object is stored as.
#[derive(Clone, Copy)]
pub(crate) struct StoredElementSeed<'c> {
    /// Where a refusal is recorded.
    pub(crate) context: &'c DecodeContext,
    /// The attribute, named in a refusal.
    pub(crate) attribute: &'c AttributeName,
    /// The stored text the element is read from, which it is borrowed from.
    pub(crate) text: &'c str,
}

impl<'de> DeserializeSeed<'de> for StoredElementSeed<'_> {
    type Value = Decoded;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Decoded, D::Error> {
        // A JSON reader tells an object from a scalar only by reading it, so
        // the element is captured once and read as what it turns out to be.
        let written = JsonPiece::seed(self.text).deserialize(deserializer)?.text();
        let owner = Some(self.attribute);
        if written.starts_with('{') {
            return ElementSeed { context: self.context, owner }
                .deserialize(&mut sonic_rs::Deserializer::from_str(written))
                .map_err(|error| D::Error::custom(JsonErrorText::new(&error)));
        }
        let scalar = RawScalar::from_written(Cow::Borrowed(written)).map_err(|error| D::Error::custom(JsonErrorText::new(&error)))?;
        Decoded::bare_scalar(scalar, owner).map_err(|refusal| self.context.refuse(refusal))
    }
}
