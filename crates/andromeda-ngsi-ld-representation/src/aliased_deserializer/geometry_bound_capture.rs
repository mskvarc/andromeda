//! A geometry of a body decoded straight from its text, read within the
//! position limit the body is read within.
//!
//! A geometry is recorded ordinate by ordinate, so a body that will be refused
//! for the size of a geometry (clause 6.3.2) costs what the limit costs only
//! when the geometry's reader knows the limit before it reads. A body type read
//! by derives has no way to hand the limit down to a member, so the reader of
//! the member asks its deserializer for it. An
//! [`AliasedDeserializer`](crate::aliased_deserializer::AliasedDeserializer)
//! reading a body within a limit answers with an object of two members, the
//! limit and the value, each named by the reading itself, which no body holds;
//! every other deserializer, a body read without a limit or a stored document
//! read by the JSON reader alone, hands the value over without one. A reader
//! of the path a decoding took leaves those members out
//! ([`is_bound_answer_member`]).
//!
//! The capture asks for a newtype of a name only the aliased deserializer
//! recognises. The JSON reader, and a JSON tree read as a deserializer, hand
//! a newtype of any name they do not reserve over as the value itself, so a
//! member read without a limit is read as written too.

use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use serde::de::{
    DeserializeSeed,
    Deserializer,
    Error as DeserializeError,
    IgnoredAny,
    MapAccess,
    Visitor,
    value::{BorrowedStrDeserializer, UsizeDeserializer},
};
use std::{fmt, mem, num::NonZeroUsize};
use thiserror::Error;

/// The newtype name a [`GeometryBoundCapture`] asks its deserializer for.
pub(crate) const GEOMETRY_BOUND_CAPTURE: &str = "$andromeda_ngsi_ld_representation::GeometryBound";

/// What the name of each member of a bounded answer opens with.
const ANSWER_MEMBER: &str = "$andromeda_ngsi_ld_representation::GeometryBound::";

/// The member of a bounded answer holding the limit.
const LIMIT_MEMBER: &str = "$andromeda_ngsi_ld_representation::GeometryBound::limit";

/// The member of a bounded answer holding the value.
const VALUE_MEMBER: &str = "$andromeda_ngsi_ld_representation::GeometryBound::value";

/// Whether `name` names a member of the answer a reading within a limit gives
/// a [`GeometryBoundCapture`], which is no member of any body.
#[must_use]
pub fn is_bound_answer_member(name: &str) -> bool {
    name.starts_with(ANSWER_MEMBER)
}

/// The seed `seed` makes of the position limit the value is read within, or
/// of no limit, handed the value.
#[derive(Debug, Clone, Copy)]
pub struct GeometryBoundCapture<F>(F);

impl<F> GeometryBoundCapture<F> {
    /// Read the value by the seed `seed` makes of its position limit.
    #[must_use]
    pub const fn new(seed: F) -> GeometryBoundCapture<F> {
        GeometryBoundCapture(seed)
    }
}

impl<'de, F, S> DeserializeSeed<'de> for GeometryBoundCapture<F>
where
    F: FnOnce(Option<GeometryPositionLimit>) -> S,
    S: DeserializeSeed<'de>,
{
    type Value = S::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<S::Value, D::Error> {
        deserializer.deserialize_newtype_struct(GEOMETRY_BOUND_CAPTURE, self)
    }
}

impl<'de, F, S> Visitor<'de> for GeometryBoundCapture<F>
where
    F: FnOnce(Option<GeometryPositionLimit>) -> S,
    S: DeserializeSeed<'de>,
{
    type Value = S::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a geometry and the position limit it is read within")
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<S::Value, D::Error> {
        (self.0)(None).deserialize(deserializer)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut bounded: A) -> Result<S::Value, A::Error> {
        let Some((IgnoredAny, positions)) = bounded.next_entry::<IgnoredAny, NonZeroUsize>()? else {
            return Err(A::Error::invalid_length(0, &self));
        };
        let Some(IgnoredAny) = bounded.next_key::<IgnoredAny>()? else {
            return Err(A::Error::invalid_length(1, &"a position limit and the geometry read within it"));
        };
        bounded.next_value_seed((self.0)(Some(GeometryPositionLimit::new(positions))))
    }
}

/// The answer of a deserializer reading within a position limit: an object of
/// the limit, then the value it is read within.
pub(crate) struct BoundedValue<D> {
    /// The members not yet handed over.
    remaining: AnswerMembers<D>,
}

/// The members of a bounded answer not yet handed over.
enum AnswerMembers<D> {
    /// The limit, then the value.
    Both(GeometryPositionLimit, D),
    /// The value.
    Value(D),
    /// None.
    Exhausted,
}

/// A value asked of a bounded answer after both of its members were handed
/// over.
#[derive(Debug, Error)]
#[error("a bounded geometry answer holds a position limit and a value only")]
struct AnswerExhausted;

impl<D> BoundedValue<D> {
    /// The limit `positions`, then `value`.
    pub(crate) const fn new(positions: GeometryPositionLimit, value: D) -> BoundedValue<D> {
        BoundedValue {
            remaining: AnswerMembers::Both(positions, value),
        }
    }
}

impl<'de, D: Deserializer<'de>> MapAccess<'de> for BoundedValue<D> {
    type Error = D::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, D::Error> {
        let name = match &self.remaining {
            AnswerMembers::Both(..) => LIMIT_MEMBER,
            AnswerMembers::Value(_) => VALUE_MEMBER,
            AnswerMembers::Exhausted => return Ok(None),
        };
        seed.deserialize(BorrowedStrDeserializer::<D::Error>::new(name)).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, D::Error> {
        match mem::replace(&mut self.remaining, AnswerMembers::Exhausted) {
            AnswerMembers::Both(positions, value) => {
                self.remaining = AnswerMembers::Value(value);
                seed.deserialize(UsizeDeserializer::<D::Error>::new(positions.get()))
            }
            AnswerMembers::Value(value) => seed.deserialize(value),
            AnswerMembers::Exhausted => Err(D::Error::custom(AnswerExhausted)),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(match self.remaining {
            AnswerMembers::Both(..) => 2,
            AnswerMembers::Value(_) => 1,
            AnswerMembers::Exhausted => 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        aliased_deserializer::{
            AliasedDeserializer,
            geometry_bound_capture::{GEOMETRY_BOUND_CAPTURE, GeometryBoundCapture, is_bound_answer_member},
            typed_member_capture::TypedMemberCapture,
        },
        compact_node::context_reading::ContextReading,
    };
    use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
    use serde::{
        Deserialize,
        Deserializer,
        de::{DeserializeSeed, IgnoredAny, MapAccess, Visitor},
    };
    use sonic_rs::{Deserializer as JsonReader, Read};
    use std::{fmt, num::NonZeroUsize};

    /// Reads a value, keeping the position limit it was handed.
    struct Bounded(Option<GeometryPositionLimit>);

    impl<'de> DeserializeSeed<'de> for Bounded {
        type Value = Option<usize>;

        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<usize>, D::Error> {
            IgnoredAny::deserialize(deserializer)?;
            Ok(self.0.map(GeometryPositionLimit::get))
        }
    }

    /// A member read through the capture, as a body type's geometry is.
    struct Geometry(Option<usize>);

    impl<'de> Deserialize<'de> for Geometry {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Geometry, D::Error> {
            GeometryBoundCapture::new(Bounded).deserialize(deserializer).map(Geometry)
        }
    }

    #[derive(Deserialize)]
    struct Area {
        outline: Option<Vec<Geometry>>,
    }

    #[derive(Deserialize)]
    struct Body {
        areas: Vec<Area>,
    }

    const BODY: &str = r#"{"areas": [{"outline": [[[0, 0], [1, 1]]]}]}"#;

    fn seven() -> GeometryPositionLimit {
        GeometryPositionLimit::new(NonZeroUsize::new(7).expect("a positive limit"))
    }

    /// The limits the geometries of `BODY` were handed, read by `read`.
    fn handed(read: impl FnOnce(&mut JsonReader<Read<'_>>) -> Result<Body, sonic_rs::Error>) -> Vec<Option<usize>> {
        let mut reader = JsonReader::from_str(BODY);
        let body = read(&mut reader).expect("the body reads");
        body.areas
            .into_iter()
            .flat_map(|area| area.outline.unwrap_or_default())
            .map(|geometry| geometry.0)
            .collect()
    }

    #[test]
    fn a_body_read_within_a_limit_hands_it_to_a_geometry_at_any_depth() {
        let limits = handed(|reader| Body::deserialize(AliasedDeserializer::within(reader, ContextReading::keyword_spellings(), seven())));
        pretty_assertions::assert_eq!(limits, [Some(7)]);
    }

    #[test]
    fn a_body_read_without_a_limit_or_by_the_json_reader_alone_hands_none() {
        pretty_assertions::assert_eq!(
            handed(|reader| Body::deserialize(AliasedDeserializer::new(reader, ContextReading::keyword_spellings()))),
            [None]
        );
        pretty_assertions::assert_eq!(handed(|reader| Body::deserialize(reader)), [None]);
    }

    /// A geometry read as a typed member asks for its limit first, on the
    /// deserializer of the body, and reads its typed member within it.
    #[test]
    fn a_limit_asked_before_a_typed_member_is_handed_through_it() {
        let mut reader = JsonReader::from_str(r#"{"type": "Point", "coordinates": [1, 2]}"#);
        let handed = GeometryBoundCapture::new(|positions| TypedMemberCapture::new(Bounded(positions)))
            .deserialize(AliasedDeserializer::within(&mut reader, ContextReading::keyword_spellings(), seven()))
            .expect("the member reads");
        pretty_assertions::assert_eq!(handed, Some(7));
    }

    /// Collects the member names of a map.
    struct MemberNames;

    impl<'de> Visitor<'de> for MemberNames {
        type Value = Vec<String>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a map")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Vec<String>, A::Error> {
            let mut names = Vec::new();
            while let Some((name, IgnoredAny)) = map.next_entry::<String, IgnoredAny>()? {
                names.push(name);
            }
            Ok(names)
        }
    }

    /// The answer to a geometry asking for its limit is an object of two
    /// members, each named by the reading, so a reader of the path a decoding
    /// took tells them from the members of the body.
    #[test]
    fn a_bounded_answer_holds_two_members_no_body_holds() {
        let mut reader = JsonReader::from_str(r#"{"type": "Point", "coordinates": [1, 2]}"#);
        let names = AliasedDeserializer::within(&mut reader, ContextReading::keyword_spellings(), seven())
            .deserialize_newtype_struct(GEOMETRY_BOUND_CAPTURE, MemberNames)
            .expect("the answer reads");
        pretty_assertions::assert_eq!(names.len(), 2);
        assert!(names.iter().all(|name| is_bound_answer_member(name)), "{names:?}");
        assert!(!is_bound_answer_member("location"));
        assert!(!is_bound_answer_member("coordinates"));
    }
}
