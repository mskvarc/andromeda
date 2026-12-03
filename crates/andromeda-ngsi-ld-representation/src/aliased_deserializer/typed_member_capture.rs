//! A typed member of a body decoded straight from its text, decoded through
//! the typed-member reading of the body's reading.
//!
//! An [`AliasedDeserializer`](crate::aliased_deserializer::AliasedDeserializer)
//! reads a body under the core terms its names stand for, with the container
//! of every term undone and the clause 4.4 keyword spellings read as `id` and
//! `type`. A typed member whose objects hold core terms of their own (a
//! `GeoJSON` geometry a registration writes) is read as the same member of a
//! compact node is: under the same aliases and containers, the container
//! undone only for a term that stands for a core term, and the keyword
//! spellings left for the member's own decoding to read. A member written
//! under the Core @context alone is handed over as written.
//!
//! The capture asks its deserializer for a newtype of a name only the aliased
//! deserializer recognises. Every deserializer of `serde_json` hands the
//! content of any other newtype over as written, so a member decoded without
//! a context is read as written too.

use serde::de::{DeserializeSeed, Deserializer, Visitor};
use std::fmt;

/// The newtype name a [`TypedMemberCapture`] asks its deserializer for.
pub(crate) const TYPED_MEMBER_CAPTURE: &str = "$andromeda_ngsi_ld_representation::TypedMember";

/// `seed`, handed the value of a typed member of a body through the
/// typed-member reading of the reading the body is decoded under.
#[derive(Debug, Clone, Copy)]
pub struct TypedMemberCapture<S>(S);

impl<S> TypedMemberCapture<S> {
    /// Capture the typed member `seed` decodes.
    #[must_use]
    pub const fn new(seed: S) -> TypedMemberCapture<S> {
        TypedMemberCapture(seed)
    }
}

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for TypedMemberCapture<S> {
    type Value = S::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<S::Value, D::Error> {
        deserializer.deserialize_newtype_struct(TYPED_MEMBER_CAPTURE, self)
    }
}

impl<'de, S: DeserializeSeed<'de>> Visitor<'de> for TypedMemberCapture<S> {
    type Value = S::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a typed member")
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<S::Value, D::Error> {
        self.0.deserialize(deserializer)
    }
}
