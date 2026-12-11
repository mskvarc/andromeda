//! One collection written member by member, held to the page's byte bound.
//!
//! A page is written as the members arrive: the envelope opens, each member
//! is serialised in turn, the envelope closes. Each of these pieces is
//! rendered into one reused buffer and handed whole to one [`CeilingWriter`],
//! so the member that would take the page past its bound is refused before
//! any later member is rendered. The bytes are those the serialiser writes for
//! the whole collection in one call: the envelope is the compact punctuation
//! the serialiser writes around a sequence or a map, and every member is
//! written by its own compact serialiser, which writes nested values
//! identically.

use crate::{
    ceiling_writer::{CeilingRefusal, CeilingWriter},
    entity_body::feature_collection::FEATURE_COLLECTION,
    error::{RenderError, RenderedShape},
    page_ceiling::{PageBound, PageTooLarge},
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_vocabulary::keyword;
use serde::Serialize;
use std::io::Write;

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

impl EnvelopeClose {
    /// The bytes that close the collection.
    const fn bytes(self) -> &'static [u8] {
        match self {
            EnvelopeClose::Array => b"]",
            EnvelopeClose::FeatureCollection => b"]}",
        }
    }
}

/// A collection being written into `W`.
#[derive(Debug)]
pub(crate) struct PageWriter<W> {
    /// The sink, counting every byte against the page's bound.
    sink: CeilingWriter<W>,
    /// The piece being rendered before the sink takes it whole; emptied after
    /// every piece, so it keeps the capacity of the largest member.
    piece: Vec<u8>,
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
    /// the bound, [`RenderError::Serialization`] when the envelope's
    /// `@context` cannot be serialised and [`RenderError::Write`] when `writer`
    /// fails.
    pub(crate) fn begin(
        writer: W,
        envelope: CollectionEnvelope<'_>,
        bound: PageBound,
        members: usize,
        shape: RenderedShape,
    ) -> Result<PageWriter<W>, RenderError> {
        let mut page = PageWriter {
            sink: CeilingWriter::new(writer, bound.limit()),
            piece: Vec::new(),
            close: match envelope {
                CollectionEnvelope::Array => EnvelopeClose::Array,
                CollectionEnvelope::FeatureCollection { .. } => EnvelopeClose::FeatureCollection,
            },
            members,
            written: 0,
            shape,
        };
        open_envelope(&mut page.piece, envelope).map_err(|source| RenderError::serialization(shape, source))?;
        page.hand_over()?;
        Ok(page)
    }

    /// Write the next member.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the member takes the page
    /// past its bound, [`RenderError::Serialization`] when it cannot be
    /// serialised and [`RenderError::Write`] when the sink fails.
    pub(crate) fn member<T: Serialize>(&mut self, member: &T) -> Result<(), RenderError> {
        if self.written > 0 {
            self.piece.push(b',');
        }
        if let Err(source) = sonic_rs::to_writer(&mut self.piece, member) {
            self.piece.clear();
            return Err(RenderError::serialization(self.shape, source));
        }
        self.hand_over()?;
        self.written += 1;
        Ok(())
    }

    /// Close the collection and hand back the sink.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the closing bytes take the
    /// page past its bound, and [`RenderError::Write`] when the sink fails.
    pub(crate) fn finish(mut self) -> Result<W, RenderError> {
        self.piece.extend_from_slice(self.close.bytes());
        self.hand_over()?;
        Ok(self.sink.into_inner())
    }

    /// Hand the rendered piece to the sink whole: a refusal of the bound when
    /// it passes the bound, the sink's failure when the sink fails.
    fn hand_over(&mut self) -> Result<(), RenderError> {
        let handed = self.sink.admit(&self.piece);
        self.piece.clear();
        handed.map_err(|refusal| match refusal {
            CeilingRefusal::Reached(reached) => RenderError::PageTooLarge(PageTooLarge {
                reached,
                written: self.written,
                members: self.members,
                ceiling: self.sink.limit(),
            }),
            CeilingRefusal::Write(source) => RenderError::write(self.shape, source),
        })
    }
}

/// Write the bytes that open `envelope` into `piece`.
fn open_envelope(piece: &mut Vec<u8>, envelope: CollectionEnvelope<'_>) -> Result<(), sonic_rs::Error> {
    if let CollectionEnvelope::FeatureCollection { context } = envelope {
        piece.push(b'{');
        if let Some(context) = context {
            object_member(piece, keyword::CONTEXT, context)?;
            piece.push(b',');
        }
        object_member(piece, TYPE, FEATURE_COLLECTION)?;
        piece.push(b',');
        object_key(piece, FEATURES)?;
    }
    piece.push(b'[');
    Ok(())
}

/// Write one member of an object into `piece`: its key, then `value`.
fn object_member<T: Serialize + ?Sized>(piece: &mut Vec<u8>, key: &str, value: &T) -> Result<(), sonic_rs::Error> {
    object_key(piece, key)?;
    sonic_rs::to_writer(&mut *piece, value)
}

/// Write the key of an object member and the separator its value follows into
/// `piece`.
fn object_key(piece: &mut Vec<u8>, key: &str) -> Result<(), sonic_rs::Error> {
    sonic_rs::to_writer(&mut *piece, key)?;
    piece.push(b':');
    Ok(())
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
    use sonic_rs::json;

    /// A member serialised as an object of one string.
    #[derive(Serialize)]
    struct Member {
        id: &'static str,
    }

    fn located_building(id: &str) -> Entity {
        sonic_rs::from_value(&json!({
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
            sonic_rs::to_string(&members).expect("a whole collection")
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
                sonic_rs::to_string(&FeatureCollection { features, context }).expect("a whole collection")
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
    /// members with their separator are 22 bytes, and the third member with
    /// its separator takes the page to 33, past the ceiling of 25.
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
        pretty_assertions::assert_eq!((refusal.written, refusal.members, refusal.ceiling, refusal.reached), (2, 5, 25, 33));
        pretty_assertions::assert_eq!(page.sink.into_inner().len(), 22);
    }

    #[test]
    fn a_page_exactly_at_the_ceiling_is_served_and_one_byte_over_is_refused() {
        let body = sonic_rs::to_string(&members()).expect("a whole collection");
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
