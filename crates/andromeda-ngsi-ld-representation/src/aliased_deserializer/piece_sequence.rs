//! The values of a map container, delivered as the elements of one array.
//!
//! Each element stays the text it was written as, so a value the resource
//! captures as JSON of its own is handed over as written.

use crate::aliased_deserializer::held_text::HeldText;
use serde::{
    de::{DeserializeSeed, Deserializer, SeqAccess, Visitor},
    forward_to_deserialize_any,
};
use std::slice::Iter;

/// A deserializer over held values that delivers them as one array.
#[derive(Debug)]
pub(crate) struct PieceSequence<'p, 'de> {
    /// The values still to be delivered, in order.
    pieces: Iter<'p, HeldText<'de>>,
}

impl<'p, 'de> PieceSequence<'p, 'de> {
    /// The array whose elements are `pieces`.
    pub(crate) fn new(pieces: &'p [HeldText<'de>]) -> PieceSequence<'p, 'de> {
        PieceSequence { pieces: pieces.iter() }
    }
}

impl<'de> Deserializer<'de> for PieceSequence<'_, 'de> {
    type Error = sonic_rs::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, sonic_rs::Error> {
        visitor.visit_seq(self)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, sonic_rs::Error> {
        visitor.visit_some(self)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

impl<'de> SeqAccess<'de> for PieceSequence<'_, 'de> {
    type Error = sonic_rs::Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, sonic_rs::Error> {
        self.pieces.next().map(|piece| piece.deserialized_by(seed)).transpose()
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.pieces.len())
    }
}
