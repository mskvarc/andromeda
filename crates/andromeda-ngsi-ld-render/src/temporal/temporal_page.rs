//! A page of Temporal Evolutions written one evolution at a time (clause
//! 5.7.4, and the collection a clause 4.5.23 flat join answers).
//!
//! The page is an array whose every evolution carries the body's `@context`
//! (clause 6.3.6), written as each is pushed and held to the page's ceiling:
//! the evolution that takes the page past it is refused, and none after it is
//! rendered.

use crate::{
    error::{RenderError, RenderedShape},
    page_ceiling::{PageBound, PageByteCeiling},
    page_writer::{CollectionEnvelope, PageWriter},
    response::{ResponseHead, ResponseRenderer},
    temporal::temporal_response::{TemporalRendering, TemporalRepresentation, TemporalRoot},
};
use andromeda_http_headers::language::LanguageFilter;
use std::io::Write;

/// A page of Temporal Evolutions being written into `W`.
#[derive(Debug)]
pub struct TemporalPage<'a, W> {
    /// The collection, held to the page's ceiling.
    page: PageWriter<W>,
    /// How each evolution is written, and the head of the response.
    rendering: TemporalRendering<'a>,
}

impl<'a> ResponseRenderer<'a> {
    /// Open a page of `members` Temporal Evolutions over `writer`, in
    /// `representation`, negotiated against `language_filter` (clause 4.15)
    /// and held to `ceiling`.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::TemporalGeoJson`] for the `GeoJSON` media type,
    /// [`RenderError::PageTooLarge`] when the envelope alone passes the
    /// ceiling, and [`RenderError::Write`] when `writer` fails.
    pub fn start_temporal_page<W: Write>(
        self,
        writer: W,
        representation: TemporalRepresentation,
        language_filter: Option<&'a LanguageFilter>,
        ceiling: PageByteCeiling,
        members: usize,
    ) -> Result<TemporalPage<'a, W>, RenderError> {
        let rendering = TemporalRendering::of(self, representation, language_filter)?;
        let page = PageWriter::begin(
            writer,
            CollectionEnvelope::Array,
            PageBound::Ceiling(ceiling),
            members,
            RenderedShape::TemporalEntity,
        )?;
        Ok(TemporalPage { page, rendering })
    }
}

impl<W: Write> TemporalPage<'_, W> {
    /// Write the next evolution of the page.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the evolution takes the page
    /// past its ceiling, [`RenderError::Serialization`] when it cannot be
    /// serialised and [`RenderError::Write`] when the sink fails.
    pub fn push(&mut self, root: &TemporalRoot<'_>) -> Result<(), RenderError> {
        self.page.member(&self.rendering.presentation().body(root))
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
        Ok((self.rendering.head, written))
    }
}
