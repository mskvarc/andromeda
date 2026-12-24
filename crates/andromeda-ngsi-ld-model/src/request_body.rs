//! Reading a request body straight from the JSON text it arrived as.
//!
//! An NGSI-LD request body is decoded from its text, never from a JSON tree
//! parsed first: a tree costs an allocation per value, and an Entity carrying
//! a geometry of a million positions is millions of values. Its top-level
//! `@context` member is not part of the resource: clause 6.3.5 has an
//! `application/ld+json` body name its context there, and the transport reads
//! it before the body is decoded, so the decoding skips it.
//!
//! The body is read "according to the @context" (clause 5.5.4): a member
//! written `@id` or `@type` (clause 4.4), or under a term the request's
//! context defines for a core term (clause 5.5.7), is read as that core term.
//! The decoding takes the [`ContextReading`] of the admitted context: a member
//! written in the shape the container of its term gives (JSON-LD 1.1 section
//! 4.6, clause 5.5.7) is read as the same member written without it. The
//! reading is applied through the one reader every compact document is read
//! with.

use crate::{
    attribute::member_reading::MemberReading,
    bounded_read_failure::BoundedReadFailure,
    entity::{Entity, EntityPatch},
    node_refusal::NodeReadError,
    query::body::Query,
    request_node::{NodeRead, read_bounded_request_node, read_request_node},
    snapshot_clone::SnapshotCloneInput,
    snapshot_input::SnapshotInput,
    snapshot_patch::SnapshotPatch,
};
use andromeda_json_literal::piece::{JsonPiece, JsonString};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_representation::{
    aliased_deserializer::AliasedDeserializer,
    compact_node::{CompactNode, context_reading::ContextReading, produced_node::ProducedNode},
};
use andromeda_ngsi_ld_vocabulary::keyword;
use serde::{
    Deserialize,
    Deserializer,
    de::{
        DeserializeOwned,
        DeserializeSeed,
        Error as DeserializeError,
        IgnoredAny,
        MapAccess,
        Visitor,
        value::{BorrowedStrDeserializer, MapAccessDeserializer, StringDeserializer},
    },
};
use sonic_rs::{Deserializer as JsonReader, Read as JsonText};
use std::{borrow::Cow, fmt, marker::PhantomData};

/// How much of a request body is recorded before the rest is skipped, so that
/// a body the broker will refuse for its size (clause 6.3.2) costs what the
/// bounds cost whatever its size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecodeBounds {
    /// The positions one geometry may hold.
    geometry_positions: GeometryPositionLimit,
    /// The values one entity may hold.
    entity_values: JsonValueLimit,
}

impl DecodeBounds {
    /// Bounds for geometries of `geometry_positions` and entities of
    /// `entity_values`.
    #[must_use]
    pub const fn new(geometry_positions: GeometryPositionLimit, entity_values: JsonValueLimit) -> DecodeBounds {
        DecodeBounds {
            geometry_positions,
            entity_values,
        }
    }

    /// The positions one geometry may hold.
    #[must_use]
    pub const fn geometry_positions(self) -> GeometryPositionLimit {
        self.geometry_positions
    }

    /// The values one entity may hold.
    #[must_use]
    pub const fn entity_values(self) -> JsonValueLimit {
        self.entity_values
    }
}

/// How a request body type is read within the [`DecodeBounds`] the HTTP stack
/// publishes on a request.
///
/// A geometry is recorded ordinate by ordinate and a growing member entry by
/// entry, so a body type that holds either is read within the bounds. Every
/// [`RequestBody`] declares how, once, as [`RequestBody::BOUNDING`], and
/// [`read_within_bounds`] reads a body by it.
pub enum Bounding<T> {
    /// The type holds neither a geometry nor a member that grows without
    /// bound, so a body is read whole, as [`RequestBody::from_request_text`]
    /// reads it, at a cost its value count already bounds.
    NothingToBound,
    /// The type is read by this reading, which records each geometry no
    /// further than a geometry of the bounds' positions can hold and, in an
    /// entity, each member that grows without bound no further than the
    /// bounds' entity values (clause 6.3.2), so refusing an oversized body
    /// costs what the bounds cost whatever its size.
    Within(fn(JsonPiece<'_>, ContextReading<'_>, DecodeBounds) -> Result<T, BoundedReadFailure>),
}

/// How the decoding of a request body type takes a member written under a
/// term that redefines a core term (clause 5.5.7).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeldMembers {
    /// The decoding holds such a member as written, or meets none: an entity
    /// keeps it for the JSON-LD processor to expand with the rest of the
    /// entity, so nothing reads it before the body is decoded.
    AsWritten,
    /// The decoding reads such a member in the core member's place as the
    /// JSON-LD processor expands it, so the processor reads every one before
    /// the body is decoded.
    ReadByProcessor,
}

/// A resource an NGSI-LD request body is decoded into.
pub trait RequestBody: DeserializeOwned {
    /// How a body of this type is read within the decode bounds.
    const BOUNDING: Bounding<Self>;

    /// How a body of this type takes a member written under a term that
    /// redefines a core term.
    const HELD_MEMBERS: HeldMembers;

    /// Decode the resource from `piece`, the one JSON value of a request body
    /// already read as one, skipping its top-level `@context` member, each
    /// member read under the core term `reading` says it stands for and
    /// without the container of its term.
    ///
    /// The result is the one the type's own decoding gives for the body with
    /// that member removed, its core terms spelled as such and its containers
    /// undone, read as the JSON reader reads it in one pass. A type decodes a
    /// body here alone: [`RequestBody::from_request_text`] reads the text into
    /// a piece and hands it over.
    ///
    /// # Errors
    ///
    /// Returns the reader's failure, positioned in the text.
    fn from_request_piece(piece: JsonPiece<'_>, reading: ContextReading<'_>) -> Result<Self, sonic_rs::Error> {
        read_context_free(piece.text(), reading, None, DeserializedFromMembers::<Self>(PhantomData))
    }

    /// Decode the resource from the JSON text of a request body that nothing
    /// has read yet, as [`RequestBody::from_request_piece`] decodes the one
    /// JSON value the text holds.
    ///
    /// # Errors
    ///
    /// Returns the reader's failure for bytes that are no UTF-8 or no single
    /// JSON value, and the failure of [`RequestBody::from_request_piece`].
    fn from_request_text(text: &[u8], reading: ContextReading<'_>) -> Result<Self, sonic_rs::Error> {
        Self::from_request_piece(JsonPiece::read(text)?, reading)
    }
}

/// Decode a `T` from the JSON text of a request body that nothing has read
/// yet, as [`read_piece_within_bounds`] decodes the one JSON value it holds.
///
/// # Errors
///
/// Returns the reader's failure for bytes that are no UTF-8 or no single JSON
/// value, and the failure of [`read_piece_within_bounds`].
pub fn read_within_bounds<T: RequestBody>(text: &[u8], reading: ContextReading<'_>, bounds: DecodeBounds) -> Result<T, BoundedReadFailure> {
    read_piece_within_bounds(JsonPiece::read(text)?, reading, bounds)
}

/// Decode a `T` from `piece`, the one JSON value of a request body, as
/// [`RequestBody::from_request_piece`] does, within `bounds` as
/// [`RequestBody::BOUNDING`] declares for `T`.
///
/// # Errors
///
/// Returns [`BoundedReadFailure::Unreadable`] with the reader's failure,
/// positioned in the text, and [`BoundedReadFailure::OverBudget`] for an
/// entity the reading found over its value limit.
pub fn read_piece_within_bounds<T: RequestBody>(piece: JsonPiece<'_>, reading: ContextReading<'_>, bounds: DecodeBounds) -> Result<T, BoundedReadFailure> {
    match T::BOUNDING {
        Bounding::Within(read) => read(piece, reading, bounds),
        Bounding::NothingToBound => Ok(T::from_request_piece(piece, reading)?),
    }
}

/// Decode a `T` as [`RequestBody::from_request_piece`] decodes it by default,
/// through the type's own decoding, each geometry whose reader asks the body's
/// reading for its position limit recorded no further than a geometry of the
/// bounds' positions can hold (clause 6.3.2).
///
/// # Errors
///
/// Returns [`BoundedReadFailure::Unreadable`] with the reader's failure,
/// positioned in the text.
pub fn read_members_within<T: DeserializeOwned>(piece: JsonPiece<'_>, reading: ContextReading<'_>, bounds: DecodeBounds) -> Result<T, BoundedReadFailure> {
    Ok(read_context_free(
        piece.text(),
        reading,
        Some(bounds.geometry_positions()),
        DeserializedFromMembers::<T>(PhantomData),
    )?)
}

impl RequestBody for Query {
    /// The reference geometries of its `geoQ` and its `ordering` are recorded
    /// within the bounds.
    const BOUNDING: Bounding<Query> = Bounding::Within(read_members_within);
    const HELD_MEMBERS: HeldMembers = HeldMembers::ReadByProcessor;
}

impl RequestBody for SnapshotInput {
    /// The reference geometries of each query it holds are recorded within
    /// the bounds, as a [`Query`]'s are.
    const BOUNDING: Bounding<SnapshotInput> = Bounding::Within(read_members_within);
    const HELD_MEMBERS: HeldMembers = HeldMembers::ReadByProcessor;
}

impl RequestBody for SnapshotPatch {
    const BOUNDING: Bounding<SnapshotPatch> = Bounding::NothingToBound;
    const HELD_MEMBERS: HeldMembers = HeldMembers::ReadByProcessor;
}

impl RequestBody for SnapshotCloneInput {
    const BOUNDING: Bounding<SnapshotCloneInput> = Bounding::NothingToBound;
    const HELD_MEMBERS: HeldMembers = HeldMembers::ReadByProcessor;
}

impl<M: MemberReading> RequestBody for Entity<M> {
    /// Each geometry and each growing member is recorded within the bounds.
    const BOUNDING: Bounding<Entity<M>> = Bounding::Within(read_bounded_request_node);
    /// A member under a term redefining a core term is held as written, and
    /// the entity holding it is expanded by the processor whole.
    const HELD_MEMBERS: HeldMembers = HeldMembers::AsWritten;

    /// Decode an Entity from the one JSON value of a request body, read in
    /// place as a Context Producer wrote it.
    ///
    /// Each member is read from the slice of text it is, a `GeoProperty`'s
    /// geometry without any JSON tree, and every value the entity holds as
    /// JSON is admitted with its numbers in their canonical spelling. The
    /// members a producer may not supply are left out once their names are
    /// read as core terms, so no alias reaches a system member.
    fn from_request_piece(piece: JsonPiece<'_>, reading: ContextReading<'_>) -> Result<Entity<M>, sonic_rs::Error> {
        read_request_node(piece, reading)
    }
}

impl<M: MemberReading> NodeRead for Entity<M> {
    fn read_node<'n, N: CompactNode<'n>>(node: N) -> Result<Entity<M>, sonic_rs::Error> {
        Entity::<M>::from_node(ProducedNode::entity(node)).map_err(refused)
    }
}

impl<M: MemberReading> RequestBody for EntityPatch<M> {
    /// Each geometry and each growing member is recorded within the bounds,
    /// as an [`Entity`]'s are.
    const BOUNDING: Bounding<EntityPatch<M>> = Bounding::Within(read_bounded_request_node);
    /// A member under a term redefining a core term is held as written, as
    /// an [`Entity`]'s is.
    const HELD_MEMBERS: HeldMembers = HeldMembers::AsWritten;

    /// Decode a partial Entity from the one JSON value of a request body, as
    /// [`Entity`] is decoded.
    fn from_request_piece(piece: JsonPiece<'_>, reading: ContextReading<'_>) -> Result<EntityPatch<M>, sonic_rs::Error> {
        read_request_node(piece, reading)
    }
}

impl<M: MemberReading> NodeRead for EntityPatch<M> {
    fn read_node<'n, N: CompactNode<'n>>(node: N) -> Result<EntityPatch<M>, sonic_rs::Error> {
        EntityPatch::<M>::from_node(ProducedNode::entity(node)).map_err(refused)
    }
}

/// The reader's error for a body the compact model's reading refuses.
fn refused(error: NodeReadError) -> sonic_rs::Error {
    match error {
        NodeReadError::Refused(refused) => sonic_rs::Error::custom(refused),
    }
}

/// Read the object `text` holds with `visitor` through `reading`, its
/// `@context` member skipped, each geometry that asks for its limit recorded
/// within `positions` when there is such a limit.
///
/// # Errors
///
/// Returns the reader's failure, trailing content included.
fn read_context_free<'de, V: Visitor<'de>>(
    text: &'de str,
    reading: ContextReading<'_>,
    positions: Option<GeometryPositionLimit>,
    visitor: V,
) -> Result<V::Value, sonic_rs::Error> {
    read_whole(text, |reader| match positions {
        Some(positions) => AliasedDeserializer::within(reader, reading, positions).deserialize_map(ContextFree(visitor)),
        None => AliasedDeserializer::new(reader, reading).deserialize_map(ContextFree(visitor)),
    })
}

/// Read the one JSON value `text` holds with `read`, nothing written after it.
///
/// # Errors
///
/// Returns the failure of `read`, and the reader's for trailing content.
fn read_whole<'de, T>(text: &'de str, read: impl FnOnce(&mut JsonReader<JsonText<'de>>) -> Result<T, sonic_rs::Error>) -> Result<T, sonic_rs::Error> {
    let mut reader = JsonReader::from_str(text);
    let value = read(&mut reader)?;
    reader.end()?;
    Ok(value)
}

/// Hands the members of an object, its `@context` skipped, to the visitor it
/// wraps.
#[derive(Debug)]
struct ContextFree<V>(V);

impl<'de, V: Visitor<'de>> Visitor<'de> for ContextFree<V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.expecting(formatter)
    }

    fn visit_map<A: MapAccess<'de>>(self, members: A) -> Result<V::Value, A::Error> {
        self.0.visit_map(ContextFreeMembers { members })
    }
}

/// The members of an object without its `@context`.
#[derive(Debug)]
struct ContextFreeMembers<A> {
    /// The members as written.
    members: A,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for ContextFreeMembers<A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error> {
        loop {
            match self.members.next_key::<JsonString<'de>>()? {
                None => return Ok(None),
                Some(JsonString(name)) if name == keyword::CONTEXT => {
                    self.members.next_value::<IgnoredAny>()?;
                }
                Some(JsonString(Cow::Borrowed(name))) => return seed.deserialize(BorrowedStrDeserializer::new(name)).map(Some),
                Some(JsonString(Cow::Owned(name))) => return seed.deserialize(StringDeserializer::new(name)).map(Some),
            }
        }
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, A::Error> {
        self.members.next_value_seed(seed)
    }
}

/// Decodes a `T` from the members of an object through `T`'s own decoding.
#[derive(Debug)]
struct DeserializedFromMembers<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for DeserializedFromMembers<T> {
    type Value = T;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, members: A) -> Result<T, A::Error> {
        T::deserialize(MapAccessDeserializer::new(members))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        attribute::{instance::AttributeValue, written_attribute::WrittenAttribute},
        bounded_read_failure::BoundedReadFailure,
        entity::{Entity, EntityPatch},
        query::body::Query,
        received::{ReceivedDocumentError, ReceivedEntities},
        request_body::{DecodeBounds, RequestBody, read_within_bounds},
        snapshot_patch::SnapshotPatch,
        subscription_request::SubscriptionRequest,
        temporal::written_temporal_entity::WrittenTemporalEntity,
    };
    use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
    use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
    use andromeda_ngsi_ld_query::{geo::reference_geometry::ReferenceGeometry, ordering::ordering_geometry::OrderingReference};
    use andromeda_ngsi_ld_representation::{compact_node::context_reading::ContextReading, context_terms::ContextTerms};
    use sonic_rs::error::Category;
    use std::num::NonZeroUsize;

    /// A body whose last string holds two bytes that are no UTF-8.
    const NOT_UTF_8: &[u8] = b"{\"id\":\"urn:ngsi-ld:T:1\",\"type\":\"T\",\"a\":\"\xff\xfe\"}";

    /// The reader's failure a bounded reading refused a body with; `None` for
    /// an entity it found over its value limit.
    fn unreadable(failure: BoundedReadFailure) -> Option<sonic_rs::Error> {
        match failure {
            BoundedReadFailure::Unreadable(error) => Some(error),
            BoundedReadFailure::OverBudget(_) => None,
        }
    }

    /// RFC 8259 section 8.1: JSON text is UTF-8; a body holding bytes that are
    /// not is refused as a syntax error by every reading of a request body,
    /// whichever member holds them.
    #[test]
    fn a_body_holding_bytes_that_are_no_utf_8_is_refused_as_a_syntax_error() {
        let terms = ContextTerms::keyword_spellings();
        let million = NonZeroUsize::new(1_000_000).expect("a positive limit");
        let bounds = DecodeBounds::new(GeometryPositionLimit::new(million), JsonValueLimit::new(million));
        let refusals = [
            Entity::<AttributeValue>::from_request_text(NOT_UTF_8, terms.reading()).err(),
            read_within_bounds::<Entity<AttributeValue>>(NOT_UTF_8, terms.reading(), bounds)
                .err()
                .and_then(unreadable),
            EntityPatch::<AttributeValue>::from_request_text(NOT_UTF_8, terms.reading()).err(),
            SubscriptionRequest::from_request_text(NOT_UTF_8, terms.reading()).err(),
            WrittenAttribute::from_request_text(NOT_UTF_8, terms.reading()).err(),
            WrittenTemporalEntity::from_request_text(NOT_UTF_8, terms.reading()).err(),
        ];
        for (index, refusal) in refusals.into_iter().enumerate() {
            pretty_assertions::assert_eq!(refusal.map(|error| error.classify()), Some(Category::Syntax), "reading {index}");
        }
        assert!(matches!(ReceivedEntities::from_slice(NOT_UTF_8), Err(ReceivedDocumentError::Syntax(_))));
    }

    /// Bounds that hold a geometry of `count` positions.
    fn positions(count: usize) -> DecodeBounds {
        DecodeBounds::new(
            GeometryPositionLimit::new(NonZeroUsize::new(count).expect("a positive limit")),
            JsonValueLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit")),
        )
    }

    #[test]
    fn read_within_bounds_reads_a_type_with_nothing_to_bound_whole() {
        let text = br#"{"snapshotLifetime": "PT1H", "endpoint": "http://example.org/notify"}"#;
        let bounded = read_within_bounds::<SnapshotPatch>(text, ContextReading::keyword_spellings(), positions(1)).expect("the fragment reads");
        let whole = SnapshotPatch::from_request_text(text, ContextReading::keyword_spellings()).expect("the fragment reads");
        pretty_assertions::assert_eq!(format!("{bounded:?}"), format!("{whole:?}"));
    }

    /// Clause 6.3.2: a `geoQ` reference geometry past the position limit is
    /// recorded no further than the limit and read into no geometry, so the
    /// query refuses it when it is compiled; at the limit it reads as it does
    /// without the bounds.
    #[test]
    fn read_within_bounds_records_a_geo_q_past_the_limit_no_further() {
        let text = br#"{"type": "Query", "geoQ": {"georel": "intersects", "geometry": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2]]}}"#;
        let bounded = read_within_bounds::<Query>(text, ContextReading::keyword_spellings(), positions(1)).expect("the query reads");
        assert!(
            matches!(
                bounded.geo_q.as_ref().map(|constraint| &constraint.reference),
                Some(ReferenceGeometry::PastLimit { limit, .. }) if limit.get() == 1
            ),
            "{bounded:?}"
        );
        let at_the_limit = read_within_bounds::<Query>(text, ContextReading::keyword_spellings(), positions(3)).expect("the query reads");
        let whole = Query::from_request_text(text, ContextReading::keyword_spellings()).expect("the query reads");
        assert!(matches!(
            at_the_limit.geo_q.as_ref().map(|constraint| &constraint.reference),
            Some(ReferenceGeometry::Read(_))
        ));
        pretty_assertions::assert_eq!(at_the_limit, whole);
    }

    /// Clause 6.3.2: an `ordering` reference geometry past the position limit
    /// is recorded no further than the limit, as a `geoQ`'s is.
    #[test]
    fn read_within_bounds_records_an_ordering_reference_past_the_limit_no_further() {
        let text = br#"{"type": "Query", "ordering": {"orderBy": ["location;dist-asc"], "geometry": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2]]}}"#;
        let bounded = read_within_bounds::<Query>(text, ContextReading::keyword_spellings(), positions(1)).expect("the query reads");
        assert!(
            matches!(
                bounded.ordering.as_ref().and_then(|ordering| ordering.geometry.as_ref()),
                Some(OrderingReference::PastLimit(limit)) if limit.get() == 1
            ),
            "{bounded:?}"
        );
        let at_the_limit = read_within_bounds::<Query>(text, ContextReading::keyword_spellings(), positions(3)).expect("the query reads");
        pretty_assertions::assert_eq!(
            at_the_limit,
            Query::from_request_text(text, ContextReading::keyword_spellings()).expect("the query reads")
        );
    }

    /// Clause 6.3.2: a geometry past the position limit is recorded no further
    /// than the limit, so writing it back is refused; read without the bounds
    /// it is recorded whole.
    #[test]
    fn read_within_bounds_bounds_a_within_type() {
        let text = br#"{"id": "urn:ngsi-ld:Road:1", "type": "Road", "location": {"type": "GeoProperty", "value": {"type": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2]]}}}"#;
        let bounded = read_within_bounds::<Entity>(text, ContextReading::keyword_spellings(), positions(1)).expect("the body decodes");
        sonic_rs::to_string(&bounded).expect_err("a geometry past the limit is not recorded");
        let whole = <Entity>::from_request_text(text, ContextReading::keyword_spellings()).expect("the body decodes");
        sonic_rs::to_string(&whole).expect("a geometry read without the bounds is recorded whole");
    }
}
