//! Answering a temporal query with its rendered page, whichever way the page
//! was read: the Entity Map recorded, the posted query held and the response
//! assembled around the page once it is known to fit.

use crate::{
    error::TemporalResultExt,
    history_read::TemporalHistoryRead,
    state::TemporalRouteServices,
    temporal::{
        AcceptFormatNoGeo,
        ProblemResponse,
        Response,
        query::{
            page::QueriedPage,
            request_entity_map::record_query_map,
            response::{TemporalCollectionMetadata, query_response},
            response_status,
            start_rendering,
        },
    },
};
use andromeda_entity_map::{contribution::SourceContribution, recording::PageMatches, reuse::EntityMapUse};
use andromeda_http_context_registry::response_rendering::ResponseContextSource;
use andromeda_http_extraction::{api_root::ApiRoot, prefer::PreferHeader};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_http_response::rendered_response::RenderedResponse;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::page_reach::PageReach;
use andromeda_ngsi_ld_render::{page_ceiling::PageByteCeiling, response::ResponseRenderer};
use andromeda_posted_query::posted_query::PostedQuery;
use andromeda_temporal::service::TemporalRange;
use axum::http::Uri;

/// What a temporal query answers its page under, whichever way the page is
/// read.
pub(super) struct QueryAnswering<'a> {
    /// The tenant's temporal services.
    pub(super) state: &'a TemporalRouteServices,
    /// The local read of the query.
    pub(super) read: &'a TemporalHistoryRead<'a>,
    /// The element page the query answers with (clause 6.3.10).
    pub(super) queried: &'a QueriedPage,
    /// The `Prefer` header the response honours (clause 6.3.21).
    pub(super) prefer: PreferHeader,
    /// The representation the client accepts.
    pub(super) accept: AcceptFormatNoGeo,
    /// The API root the response's `@context` is hosted under.
    pub(super) api_root: &'a ApiRoot,
    /// The query a client sent by POST, held when its page points at another.
    pub(super) posted: Option<&'a PostedQuery>,
    /// The most bytes the page may render to.
    pub(super) ceiling: PageByteCeiling,
    /// The request URI every problem names.
    pub(super) uri: &'a Uri,
}

/// What the response says about the page it carries.
pub(super) struct PageOutline {
    /// The clause 6.3.17 warnings the read collected.
    pub(super) warnings: Vec<NgsiLdWarning>,
    /// The number of matches, when the request asked for it (clause 6.3.13).
    pub(super) total_count: Option<usize>,
    /// The `Content-Range` of a history the page cut short (clause 6.3.10).
    pub(super) range: Option<TemporalRange>,
    /// Whether the matches continue past the page (clause 5.5.9.1).
    pub(super) reach: PageReach,
    /// The first and last identifiers of the matching page, which a cursor
    /// pointer walks from.
    pub(super) boundary: Option<(Identifier, Identifier)>,
    /// What each context source contributed to the page.
    pub(super) contributions: Vec<SourceContribution>,
    /// What the page says of the entities a reused map lists (clause 5.5.9.3).
    pub(super) matches: PageMatches,
}

impl<'a> QueryAnswering<'a> {
    /// Start the rendering the request negotiated (clauses 6.3.6 and 6.3.12).
    ///
    /// # Errors
    ///
    /// The classified failure of resolving the response's context.
    pub(super) async fn renderer(&self) -> Result<ResponseRenderer<'a>, ProblemResponse> {
        let state = self.state;
        let source = ResponseContextSource::new(state.temporal.engine(), self.read.context, &state.context_hosting, self.api_root);
        start_rendering(source, &self.accept, self.prefer, self.uri).await
    }

    /// Answer with the `rendered` page `outline` describes, recording the
    /// Entity Map `map_use` asks for, listing `linked_ids` beside the page's
    /// matches, and holding the posted query now that the page is known to
    /// fit, so a page refused for its size leaves neither behind.
    ///
    /// # Errors
    ///
    /// The classified failure of recording the map or holding the query.
    pub(super) async fn respond(
        self,
        rendered: RenderedResponse,
        outline: PageOutline,
        linked_ids: Vec<Identifier>,
        map_use: EntityMapUse,
    ) -> Result<Response, ProblemResponse> {
        let PageOutline {
            warnings,
            total_count,
            range,
            reach,
            boundary,
            contributions,
            matches,
        } = outline;
        let status = response_status(range.as_ref(), &map_use);
        let entity_map_uri = record_query_map(&self.state.entity_maps, self.read, map_use, (contributions, matches), linked_ids, self.uri).await?;
        // Reach is read from the matching entities alone: a flat clause 4.5.23
        // join appends linked entities that accompany the result set rather
        // than belonging to it.
        let links = self.queried.links(total_count, reach, boundary);
        // A posted query is held only when its page points at another page.
        if let Some(posted) = self.posted
            && !links.is_empty()
        {
            self.state.posted_queries.hold(posted).await.with_instance(self.uri)?;
        }
        Ok(query_response(
            self.accept,
            rendered,
            TemporalCollectionMetadata {
                status,
                warnings,
                total_count,
                range,
                entity_map_uri,
                links,
            },
        ))
    }
}
