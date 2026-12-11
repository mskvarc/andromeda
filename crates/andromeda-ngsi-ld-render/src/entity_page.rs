//! A page of entities written one entity at a time (clause 6.4.3.2, and the
//! collection a clause 4.5.23 flat join answers).
//!
//! The page opens its envelope when it starts, writes each entity as it is
//! pushed and closes when it finishes, every byte held to the page's ceiling:
//! the entity that takes the page past it is refused, and none after it is
//! rendered. An `application/json` or `application/ld+json` page is an array
//! whose every entity carries the body's `@context` (clause 6.3.6); a
//! `GeoJSON` page is one `FeatureCollection` carrying it once (clauses
//! 4.5.16.3 and 4.5.17.2).

use crate::{
    entity_body::{feature_body::FeatureBody, typed_entity::TypedEntity},
    entity_response::{EntityBody, EntityPresentation, EntityRendering, typed},
    error::{RenderError, RenderedShape},
    page_ceiling::{PageBound, PageByteCeiling},
    page_writer::{CollectionEnvelope, PageWriter},
    response::{ResponseHead, ResponseRenderer},
};
use andromeda_http_headers::{language::LanguageFilter, media_type::ResponseMediaType};
use andromeda_json_literal::JsonLiteral;
use std::io::Write;

/// A page of entities being written into `W`.
#[derive(Debug)]
pub struct EntityPage<'a, W> {
    /// The collection, held to the page's ceiling.
    page: PageWriter<W>,
    /// How each entity is written.
    presentation: EntityPresentation<'a>,
    /// The `@context` every entity of an array carries, if the body carries
    /// one; a `FeatureCollection` wrote it when it opened.
    context: Option<JsonLiteral>,
    /// What the response says about itself beside its body.
    head: ResponseHead,
}

impl<'a> ResponseRenderer<'a> {
    /// Open a page of `members` entities over `writer`, negotiated against
    /// `language_filter` (clause 4.15) and held to `ceiling`.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the envelope alone passes the
    /// ceiling, and [`RenderError::Write`] when `writer` fails.
    pub fn start_entity_page<W: Write>(
        self,
        writer: W,
        language_filter: Option<&'a LanguageFilter>,
        ceiling: PageByteCeiling,
        members: usize,
    ) -> Result<EntityPage<'a, W>, RenderError> {
        let EntityRendering { presentation, context, head } = EntityRendering::of(self, language_filter);
        let bound = PageBound::Ceiling(ceiling);
        let (page, context) = match head.media_type {
            ResponseMediaType::Json | ResponseMediaType::JsonLd => (
                PageWriter::begin(writer, CollectionEnvelope::Array, bound, members, RenderedShape::Entity)?,
                context,
            ),
            ResponseMediaType::GeoJson => (
                PageWriter::begin(
                    writer,
                    CollectionEnvelope::FeatureCollection { context: context.as_ref() },
                    bound,
                    members,
                    RenderedShape::GeoJsonFeatureCollection,
                )?,
                None,
            ),
        };
        Ok(EntityPage {
            page,
            presentation,
            context,
            head,
        })
    }
}

impl<W: Write> EntityPage<'_, W> {
    /// Write the next entity of the page.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the entity takes the page
    /// past its ceiling, [`RenderError::Serialization`] when it cannot be
    /// serialised and [`RenderError::Write`] when the sink fails.
    pub fn push(&mut self, body: &EntityBody<'_>) -> Result<(), RenderError> {
        let entity = typed(self.presentation, *body);
        match self.head.media_type {
            ResponseMediaType::Json | ResponseMediaType::JsonLd => self.page.member(&TypedEntity {
                context: self.context.as_ref(),
                ..entity
            }),
            ResponseMediaType::GeoJson => {
                let feature = FeatureBody::new(&entity, self.presentation.selection, None)
                    .map_err(|error| RenderError::serialization(RenderedShape::GeoJsonFeatureCollection, error))?;
                self.page.member(&feature)
            }
        }
    }

    /// Close the page and hand back its head and the sink it was written
    /// into.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the closing bytes take the
    /// page past its ceiling, and [`RenderError::Write`] when the sink fails.
    pub fn finish(self) -> Result<(ResponseHead, W), RenderError> {
        let written = self.page.finish()?;
        Ok((self.head, written))
    }
}
