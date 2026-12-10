//! A request body decoded under the core terms its member names alias, with
//! no JSON `null` in it.
//!
//! [`CoreTermAliases`](crate::core_term_aliases::CoreTermAliases) is the one
//! rule for a core term written under another term;
//! [`AliasedNode`](crate::compact_node::aliased_node::AliasedNode) applies it
//! to a node walked in place, and [`AliasedDeserializer`] applies it to a body
//! decoded straight from its text into a typed resource, and to a typed member
//! of a compact node whose objects hold core terms. At every
//! depth each member name is read as the core term it stands for, and each
//! string of a `type` member as the class it names. A JSON `null` at any depth
//! is refused: clause 5.2.1 admits no null value for a member of any data
//! type, and an update deletes a member with the NGSI-LD Null instead (clause
//! 4.5.0). A value the resource captures as JSON of its own (a `JsonLiteral`,
//! a raw JSON text, an exact number) is handed over as written: what a document holds
//! as JSON is never renamed inside, and may hold a `null` as data. A typed
//! member the resource captures with a
//! [`TypedMemberCapture`](typed_member_capture::TypedMemberCapture) is read through
//! the typed-member reading of the same terms, as a typed member of a compact
//! node is. A body read within a position limit hands the limit to the reader
//! of each geometry that asks for it with a
//! [`GeometryBoundCapture`](geometry_bound_capture::GeometryBoundCapture), at
//! every depth.

mod aliased_access;
pub mod aliased_visitor;
pub(crate) mod body_reading;
pub mod contained_members;
pub mod geometry_bound_capture;
mod held_text;
mod piece_sequence;
pub mod typed_member_capture;
mod unlent_text;

use crate::{
    aliased_deserializer::{
        aliased_visitor::AliasedVisitor,
        body_reading::BodyReading,
        geometry_bound_capture::{BoundedValue, GEOMETRY_BOUND_CAPTURE},
        typed_member_capture::TYPED_MEMBER_CAPTURE,
    },
    compact_node::context_reading::ContextReading,
    core_term_aliases::Standing,
};
use andromeda_json_literal::LITERAL_CAPTURE;
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_number::json_value::reader_tokens::is_reader_token;
use serde::de::{Deserializer, Visitor};
use std::{borrow::Cow, cell::Cell};

/// Where the text a deserializer delivers stands.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Place<'s> {
    /// A value, standing where the standing says.
    Value(Standing),
    /// A member name, whose core term decides where the member's value
    /// stands.
    Name(&'s Cell<Standing>),
}

impl Place<'_> {
    /// The string `text`, written at this place, read through `reading`.
    pub(crate) fn read<'n>(self, reading: ContextReading<'_>, text: Cow<'n, str>) -> Cow<'n, str> {
        match self {
            Place::Value(standing) => reading.string(text, standing),
            Place::Name(value) => {
                let name = reading.member_name(text);
                value.set(Standing::of_member(&name));
                name
            }
        }
    }

    /// Where the elements of an array written at this place stand: the
    /// strings of an array a `type` member holds name classes as one string
    /// would.
    pub(crate) const fn elements(self) -> Standing {
        match self {
            Place::Value(standing) => standing,
            Place::Name(_) => Standing::Node,
        }
    }
}

/// A deserializer whose member names are read under the core terms they
/// alias, and whose members are read without the containers of their terms.
#[derive(Debug)]
pub struct AliasedDeserializer<'a, 's, D> {
    /// The deserializer of the text as written.
    inner: D,
    /// The aliases and containers the text is read through, and the position
    /// limit of its geometries.
    reading: BodyReading<'a>,
    /// Where the value it delivers stands.
    place: Place<'s>,
}

impl<'a, D> AliasedDeserializer<'a, 'static, D> {
    /// Read the document `inner` delivers through `reading`.
    #[must_use]
    pub const fn new(inner: D, reading: ContextReading<'a>) -> AliasedDeserializer<'a, 'static, D> {
        AliasedDeserializer::at(inner, BodyReading::new(reading, None), Place::Value(Standing::Node))
    }

    /// Read the document `inner` delivers through `reading`, each geometry
    /// that asks for its limit recorded no further than a geometry of
    /// `positions` positions can hold (clause 6.3.2).
    #[must_use]
    pub const fn within(inner: D, reading: ContextReading<'a>, positions: GeometryPositionLimit) -> AliasedDeserializer<'a, 'static, D> {
        AliasedDeserializer::at(inner, BodyReading::new(reading, Some(positions)), Place::Value(Standing::Node))
    }
}

impl<'a, 's, D> AliasedDeserializer<'a, 's, D> {
    /// Read the value `inner` delivers, standing at `place`, through
    /// `reading`.
    pub(crate) const fn at(inner: D, reading: BodyReading<'a>, place: Place<'s>) -> AliasedDeserializer<'a, 's, D> {
        AliasedDeserializer { inner, reading, place }
    }

    /// The deserializer as written, and `visitor` reading what it delivers
    /// through the same terms.
    fn split<V>(self, visitor: V) -> (D, AliasedVisitor<'a, 's, V>) {
        let AliasedDeserializer { inner, reading, place } = self;
        (inner, AliasedVisitor::new(visitor, reading, place))
    }

    /// The value handed to `visitor` as a typed member: through the reading a
    /// typed member of the document is decoded under, or as written where
    /// that reading applies no term.
    fn typed_member<'de, V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        let reading = self.reading.for_typed_member();
        if reading.context().reads_as_written() {
            visitor.visit_newtype_struct(self.inner)
        } else {
            visitor.visit_newtype_struct(AliasedDeserializer::at(self.inner, reading, Place::Value(Standing::Node)))
        }
    }

    /// The value handed to `visitor` with the position limit the body is read
    /// within: an object of the limit and the value, when there is a limit,
    /// and the value alone otherwise, read as this deserializer reads it
    /// either way.
    fn geometry_bound<'de, V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        match self.reading.positions() {
            Some(positions) => visitor.visit_map(BoundedValue::new(positions, self)),
            None => visitor.visit_newtype_struct(self),
        }
    }
}

/// Implements the `Deserializer` methods that take only a visitor, each
/// asking the deserializer as written with the visitor wrapped.
macro_rules! forward_to_inner {
    ($($method:ident),+ $(,)?) => {
        $(
            fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
                let (inner, visitor) = self.split(visitor);
                inner.$method(visitor)
            }
        )+
    };
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for AliasedDeserializer<'_, '_, D> {
    type Error = D::Error;

    forward_to_inner!(
        deserialize_any,
        deserialize_bool,
        deserialize_i8,
        deserialize_i16,
        deserialize_i32,
        deserialize_i64,
        deserialize_i128,
        deserialize_u8,
        deserialize_u16,
        deserialize_u32,
        deserialize_u64,
        deserialize_u128,
        deserialize_f32,
        deserialize_f64,
        deserialize_char,
        deserialize_str,
        deserialize_string,
        deserialize_bytes,
        deserialize_byte_buf,
        deserialize_option,
        deserialize_unit,
        deserialize_seq,
        deserialize_map,
        deserialize_identifier,
    );

    // A member the resource does not read is skipped as written: no name in it
    // is read, and the JSON reader reports every skipped value as a unit, which
    // is no `null` the body holds.
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
        self.inner.deserialize_ignored_any(visitor)
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value, D::Error> {
        let (inner, visitor) = self.split(visitor);
        inner.deserialize_unit_struct(name, visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value, D::Error> {
        if name == LITERAL_CAPTURE || is_reader_token(name) {
            return self.inner.deserialize_newtype_struct(name, visitor);
        }
        if name == TYPED_MEMBER_CAPTURE {
            return self.typed_member(visitor);
        }
        if name == GEOMETRY_BOUND_CAPTURE {
            return self.geometry_bound(visitor);
        }
        let (inner, visitor) = self.split(visitor);
        inner.deserialize_newtype_struct(name, visitor)
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, D::Error> {
        let (inner, visitor) = self.split(visitor);
        inner.deserialize_tuple(len, visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(self, name: &'static str, len: usize, visitor: V) -> Result<V::Value, D::Error> {
        let (inner, visitor) = self.split(visitor);
        inner.deserialize_tuple_struct(name, len, visitor)
    }

    fn deserialize_struct<V: Visitor<'de>>(self, name: &'static str, fields: &'static [&'static str], visitor: V) -> Result<V::Value, D::Error> {
        let (inner, visitor) = self.split(visitor);
        inner.deserialize_struct(name, fields, visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(self, name: &'static str, variants: &'static [&'static str], visitor: V) -> Result<V::Value, D::Error> {
        let (inner, visitor) = self.split(visitor);
        inner.deserialize_enum(name, variants, visitor)
    }

    fn is_human_readable(&self) -> bool {
        self.inner.is_human_readable()
    }
}

#[cfg(test)]
mod held_member_tests;
#[cfg(test)]
mod tests;
