//! One collection written member by member, held to the page's byte bound.
//!
//! A page is written as the members arrive: the envelope opens, each member
//! is serialised in turn, the envelope closes. Every byte goes through one
//! [`CeilingWriter`], so the member that would take the page past its bound
//! is refused before any later member is rendered. The bytes are those
//! `serde_json` writes for the whole collection in one call: the envelope is
//! spelled through the same [`CompactFormatter`] and every member through its
//! own compact serialiser, which writes nested values identically.

use crate::{
    ceiling_writer::CeilingWriter,
    entity_body::feature_collection::FEATURE_COLLECTION,
    error::{RenderError, RenderedShape},
    page_ceiling::{PageBound, PageTooLarge},
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_vocabulary::keyword;
use serde::Serialize;
use serde_json::ser::{CompactFormatter, Formatter};
use std::io::{Result as IoResult, Write};

/// The member of a `FeatureCollection` its Features are written in.
const FEATURES: &str = "features";

/// The member a `GeoJSON` object names its type in.
const TYPE: &str = "type";

/// What a collection's members are written inside.
#[derive(Debug, Clone, Copy)]
pub(crate) enum CollectionEnvelope<'a> {
    /// A JSON array of the members.
    Array,
    /// The clause 4.5.16.3 `FeatureCollection`, carrying the body's
    /// `@context` beside its Features (clauses 4.5.16.3 and 4.5.17.2).
    FeatureCollection {
        /// The `@context`, if the body carries one.
        context: Option<&'a JsonLiteral>,
    },
}

/// What closes a collection once its members are written.
#[derive(Debug, Clone, Copy)]
enum EnvelopeClose {
    /// The array's `]`.
    Array,
    /// The Features' `]` and the object's `}`.
    FeatureCollection,
}

/// A collection being written into `W`.
#[derive(Debug)]
pub(crate) struct PageWriter<W> {
    /// The sink, counting every byte against the page's bound.
    writer: CeilingWriter<W>,
    /// What closes the collection.
    close: EnvelopeClose,
    /// The members the page holds.
    members: usize,
    /// The members written whole so far.
    written: usize,
    /// The rendering a serialisation failure is reported under.
    shape: RenderedShape,
}

impl<W: Write> PageWriter<W> {
    /// Open a collection of `members` members in `envelope` over `writer`,
    /// held to `bound`.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the envelope alone passes
    /// the bound, and [`RenderError::Serialization`] when `writer` fails.
    pub(crate) fn begin(
        writer: W,
        envelope: CollectionEnvelope<'_>,
        bound: PageBound,
        members: usize,
        shape: RenderedShape,
    ) -> Result<PageWriter<W>, RenderError> {
        let mut page = PageWriter {
            writer: CeilingWriter::new(writer, bound.limit()),
            close: match envelope {
                CollectionEnvelope::Array => EnvelopeClose::Array,
                CollectionEnvelope::FeatureCollection { .. } => EnvelopeClose::FeatureCollection,
            },
            members,
            written: 0,
            shape,
        };
        let opened = open_envelope(&mut page.writer, envelope);
        page.settle(opened)?;
        Ok(page)
    }

    /// Write the next member.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the member takes the page
    /// past its bound, and [`RenderError::Serialization`] when it cannot be
    /// serialised.
    pub(crate) fn member<T: Serialize>(&mut self, member: &T) -> Result<(), RenderError> {
        let first = self.written == 0;
        let written = CompactFormatter
            .begin_array_value(&mut self.writer, first)
            .map_err(serde_json::Error::io)
            .and_then(|()| serde_json::to_writer(&mut self.writer, member))
            .and_then(|()| CompactFormatter.end_array_value(&mut self.writer).map_err(serde_json::Error::io));
        self.settle(written)?;
        self.written += 1;
        Ok(())
    }

    /// Close the collection and hand back the sink.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the closing bytes take the
    /// page past its bound, and [`RenderError::Serialization`] when `writer`
    /// fails.
    pub(crate) fn finish(mut self) -> Result<W, RenderError> {
        let closed = close_envelope(&mut self.writer, self.close).map_err(serde_json::Error::io);
        self.settle(closed)?;
        Ok(self.writer.into_inner())
    }

    /// The outcome of one write: a refusal of the bound when the sink refused
    /// it, the serialisation failure otherwise.
    fn settle(&self, outcome: Result<(), serde_json::Error>) -> Result<(), RenderError> {
        outcome.map_err(|error| match self.writer.refused_at() {
            Some(reached) => RenderError::PageTooLarge(PageTooLarge {
                reached,
                written: self.written,
                members: self.members,
                ceiling: self.writer.limit(),
            }),
            None => RenderError::serialization(self.shape, error),
        })
    }
}

/// Write the bytes that open `envelope`.
fn open_envelope<W: Write>(writer: &mut W, envelope: CollectionEnvelope<'_>) -> Result<(), serde_json::Error> {
    match envelope {
        CollectionEnvelope::Array => CompactFormatter.begin_array(writer).map_err(serde_json::Error::io),
        CollectionEnvelope::FeatureCollection { context } => {
            CompactFormatter.begin_object(writer).map_err(serde_json::Error::io)?;
            let mut first = true;
            if let Some(context) = context {
                object_member(writer, first, keyword::CONTEXT, context)?;
                first = false;
            }
            object_member(writer, first, TYPE, FEATURE_COLLECTION)?;
            object_key(writer, false, FEATURES)?;
            CompactFormatter.begin_array(writer).map_err(serde_json::Error::io)
        }
    }
}

/// Write the bytes that close a collection opened as `close` says.
fn close_envelope<W: Write>(writer: &mut W, close: EnvelopeClose) -> IoResult<()> {
    CompactFormatter.end_array(writer)?;
    match close {
        EnvelopeClose::Array => Ok(()),
        EnvelopeClose::FeatureCollection => CompactFormatter.end_object(writer),
    }
}

/// Write one member of an object: its key, then `value`.
fn object_member<W: Write, T: Serialize + ?Sized>(writer: &mut W, first: bool, key: &str, value: &T) -> Result<(), serde_json::Error> {
    object_key(writer, first, key)?;
    serde_json::to_writer(&mut *writer, value)?;
    CompactFormatter.end_object_value(writer).map_err(serde_json::Error::io)
}

/// Write the key of an object member and the separator its value follows.
fn object_key<W: Write>(writer: &mut W, first: bool, key: &str) -> Result<(), serde_json::Error> {
    CompactFormatter.begin_object_key(writer, first).map_err(serde_json::Error::io)?;
    serde_json::to_writer(&mut *writer, key)?;
    CompactFormatter.end_object_key(writer).map_err(serde_json::Error::io)?;
    CompactFormatter.begin_object_value(writer).map_err(serde_json::Error::io)
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_body::{feature_body::FeatureBody, feature_collection::FeatureCollection},
        error::{RenderError, RenderedShape},
        geometry_selection::GeometrySelection,
        notification_entity::{NotificationEntity, StampedInstants},
        page_ceiling::{PageBound, PageByteCeiling},
        page_writer::{CollectionEnvelope, PageWriter},
    };
    use andromeda_json_literal::JsonLiteral;
    use andromeda_ngsi_ld_model::entity::Entity;
    use andromeda_ngsi_ld_representation::response_format::ResponseFormat;
    use serde::Serialize;
    use serde_json::json;

    /// A member serialised as an object of one string.
    #[derive(Serialize)]
    struct Member {
        id: &'static str,
    }

    fn located_building(id: &str) -> Entity {
        serde_json::from_value(json!({
            "id": id,
            "type": "Building",
            "location": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [4, 52]}}
        }))
        .expect("a Building")
    }

    fn members() -> [Member; 3] {
        [Member { id: "urn:a" }, Member { id: "urn:b" }, Member { id: "urn:c" }]
    }

    fn written(envelope: CollectionEnvelope<'_>, members: &[Member]) -> String {
        let mut page = PageWriter::begin(Vec::new(), envelope, PageBound::Unpaged, members.len(), RenderedShape::Entity).expect("an open page");
        for member in members {
            page.member(member).expect("a written member");
        }
        String::from_utf8(page.finish().expect("a closed page")).expect("UTF-8 JSON")
    }

    #[test]
    fn an_array_page_writes_the_bytes_the_whole_collection_wrote() {
        let members = members();
        pretty_assertions::assert_eq!(
            written(CollectionEnvelope::Array, &members),
            serde_json::to_string(&members).expect("a whole collection")
        );
    }

    #[test]
    fn a_feature_collection_page_writes_the_bytes_the_whole_feature_collection_wrote() {
        let buildings = [located_building("urn:ngsi-ld:Building:1"), located_building("urn:ngsi-ld:Building:2")];
        let stamped = StampedInstants::default();
        let entities: Vec<NotificationEntity<'_>> = buildings
            .iter()
            .map(|building| NotificationEntity::new(building, &stamped, ResponseFormat::Normalized))
            .collect();
        let context = JsonLiteral::admit(r#"["https://example.org/ctx",{"a":"b"}]"#).expect("an admissible literal");
        for context in [Some(&context), None] {
            let features: Vec<FeatureBody<'_>> = entities
                .iter()
                .map(|entity| FeatureBody::new(&entity.typed(None), GeometrySelection::new(None, &[]), None).expect("a Feature"))
                .collect();
            let mut page = PageWriter::begin(
                Vec::new(),
                CollectionEnvelope::FeatureCollection { context },
                PageBound::Unpaged,
                features.len(),
                RenderedShape::GeoJsonFeatureCollection,
            )
            .expect("an open page");
            for feature in &features {
                page.member(feature).expect("a written Feature");
            }
            let paged = String::from_utf8(page.finish().expect("a closed page")).expect("UTF-8 JSON");
            pretty_assertions::assert_eq!(
                paged,
                serde_json::to_string(&FeatureCollection { features, context }).expect("a whole collection")
            );
        }
    }

    #[test]
    fn an_empty_page_is_its_envelope() {
        pretty_assertions::assert_eq!(written(CollectionEnvelope::Array, &[]), "[]");
        pretty_assertions::assert_eq!(
            written(CollectionEnvelope::FeatureCollection { context: None }, &[]),
            r#"{"type":"FeatureCollection","features":[]}"#
        );
    }

    /// Each member serialises to the 10 bytes `"abcdefgh"`: `[` and two
    /// members with their separator are 22 bytes, and the third member's
    /// separator and opening quote fit 25 while its contents do not.
    #[test]
    fn the_member_that_passes_the_ceiling_is_refused_naming_what_was_written() {
        let ceiling = PageBound::Ceiling(PageByteCeiling::new(25));
        let mut page = PageWriter::begin(Vec::new(), CollectionEnvelope::Array, ceiling, 5, RenderedShape::Entity).expect("an open page");
        page.member(&"abcdefgh").expect("the first member fits");
        page.member(&"abcdefgh").expect("the second member fits");
        let refused = page.member(&"abcdefgh");
        let Err(RenderError::PageTooLarge(refusal)) = refused else {
            panic!("the third member passes the ceiling: {refused:?}");
        };
        pretty_assertions::assert_eq!((refusal.written, refusal.members, refusal.ceiling), (2, 5, 25));
        assert!(refusal.reached > 25 && refusal.reached <= 33, "{refusal:?}");
        assert!(page.writer.into_inner().len() <= 25);
    }

    #[test]
    fn a_page_exactly_at_the_ceiling_is_served_and_one_byte_over_is_refused() {
        let body = serde_json::to_string(&members()).expect("a whole collection");
        let length = body.len();
        let fits = |bytes: usize| -> Result<Vec<u8>, RenderError> {
            let members = members();
            let ceiling = PageBound::Ceiling(PageByteCeiling::new(bytes));
            let mut page = PageWriter::begin(Vec::new(), CollectionEnvelope::Array, ceiling, members.len(), RenderedShape::Entity)?;
            for member in &members {
                page.member(member)?;
            }
            page.finish()
        };
        pretty_assertions::assert_eq!(fits(length).expect("a page at the ceiling"), body.into_bytes());
        let refused = fits(length - 1);
        let Err(RenderError::PageTooLarge(refusal)) = refused else {
            panic!("a page one byte over is refused: {refused:?}");
        };
        pretty_assertions::assert_eq!((refusal.written, refusal.reached), (3, length));
    }
}
