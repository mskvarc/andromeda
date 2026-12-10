//! A page of a collection being written into a response body.
//!
//! The page renderers of `andromeda-ngsi-ld-render` write into any sink; a
//! response writes into its chunked body. A handler starts a page here, pushes
//! each member as it has it and finishes into the [`RenderedResponse`] the
//! collection response carries, so it never holds the body itself.

use crate::{rendered_response::RenderedResponse, written_body::WrittenBody};
use andromeda_http_headers::language::LanguageFilter;
use andromeda_ngsi_ld_render::{
    entity_page::EntityPage,
    entity_response::EntityBody,
    error::RenderError,
    page_ceiling::PageByteCeiling,
    response::ResponseRenderer,
    temporal::{
        temporal_page::TemporalPage,
        temporal_response::{TemporalRepresentation, TemporalRoot},
    },
};

/// A page of entities being written into a response body.
#[derive(Debug)]
pub struct RenderingEntityPage<'a> {
    /// The page, written into the body.
    page: EntityPage<'a, WrittenBody>,
}

impl<'a> RenderingEntityPage<'a> {
    /// Open a page of `members` entities under `renderer`, negotiated against
    /// `language_filter` (clause 4.15) and held to `ceiling`.
    ///
    /// # Errors
    ///
    /// Returns the [`RenderError`] of an envelope that could not be written.
    pub fn start(
        renderer: ResponseRenderer<'a>,
        language_filter: Option<&'a LanguageFilter>,
        ceiling: PageByteCeiling,
        members: usize,
    ) -> Result<RenderingEntityPage<'a>, RenderError> {
        Ok(RenderingEntityPage {
            page: renderer.start_entity_page(WrittenBody::new(), language_filter, ceiling, members)?,
        })
    }

    /// Write the next entity of the page.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the entity takes the page
    /// past its ceiling, and the [`RenderError`] of an entity that could not
    /// be written.
    pub fn push(&mut self, body: &EntityBody<'_>) -> Result<(), RenderError> {
        self.page.push(body)
    }

    /// Close the page into the rendered body of its response.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the closing bytes take the
    /// page past its ceiling.
    pub fn finish(self) -> Result<RenderedResponse, RenderError> {
        let (head, body) = self.page.finish()?;
        Ok(RenderedResponse { body, head })
    }
}

/// A page of Temporal Evolutions being written into a response body.
#[derive(Debug)]
pub struct RenderingTemporalPage<'a> {
    /// The page, written into the body.
    page: TemporalPage<'a, WrittenBody>,
}

impl<'a> RenderingTemporalPage<'a> {
    /// Open a page of `members` Temporal Evolutions under `renderer`, in
    /// `representation`, negotiated against `language_filter` (clause 4.15)
    /// and held to `ceiling`.
    ///
    /// # Errors
    ///
    /// Returns the [`RenderError`] of an envelope that could not be written,
    /// and [`RenderError::TemporalGeoJson`] for the `GeoJSON` media type.
    pub fn start(
        renderer: ResponseRenderer<'a>,
        representation: TemporalRepresentation,
        language_filter: Option<&'a LanguageFilter>,
        ceiling: PageByteCeiling,
        members: usize,
    ) -> Result<RenderingTemporalPage<'a>, RenderError> {
        Ok(RenderingTemporalPage {
            page: renderer.start_temporal_page(WrittenBody::new(), representation, language_filter, ceiling, members)?,
        })
    }

    /// Write the next evolution of the page.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the evolution takes the page
    /// past its ceiling, and the [`RenderError`] of an evolution that could
    /// not be written.
    pub fn push(&mut self, root: &TemporalRoot<'_>) -> Result<(), RenderError> {
        self.page.push(root)
    }

    /// Close the page into the rendered body of its response.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::PageTooLarge`] when the closing bytes take the
    /// page past its ceiling.
    pub fn finish(self) -> Result<RenderedResponse, RenderError> {
        let (head, body) = self.page.finish()?;
        Ok(RenderedResponse { body, head })
    }
}
