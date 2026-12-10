//! What one page of an entity query is answered with, whichever way the page
//! was read: the renderer it is written under, and the response around the
//! written page (Table 6.4.3.2-3).
//!
//! A page is written before anything the response records is recorded: the
//! Entity Map a request mints and the posted query its pointers name are
//! recorded once the page is known to fit its byte ceiling, so a page refused
//! for its size leaves neither behind.

use crate::{
    entity::{
        AcceptFormat,
        EntityResultExt,
        GeometrySelection,
        ProblemResponse,
        Response,
        StatusCode,
        query_binding::QueryBinding,
        query_page::QueryPage,
        query_response::{QueryCollectionMetadata, query_response},
        request_entity_map::{LocalEntitySource, record_map_use},
    },
    state::EntityRouteServices,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity_map::{contribution::SourceContribution, recording::PageMatches, reuse::EntityMapUse};
use andromeda_http_context_registry::response_rendering::ResponseContextSource;
use andromeda_http_extraction::api_root::ApiRoot;
use andromeda_http_headers::{language::LanguageFilter, ngsild_warning::NgsiLdWarning};
use andromeda_http_response::{render::RenderingPreferences, rendered_response::RenderedResponse};
use andromeda_jsonld::user_context_admission::AdmittedContext;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::page_reach::PageReach;
use andromeda_ngsi_ld_render::{page_ceiling::PageByteCeiling, response::ResponseRenderer};
use andromeda_ngsi_ld_request::query::entity::{
    admitted::AdmittedEntityQuery,
    parameters::{EntityQueryParameters, EntityQueryParametersOptions},
};
use axum::http::Uri as HttpUri;

/// The request one page of an entity query answers.
pub(crate) struct PageAnswering<'a> {
    /// The tenant-scoped capabilities the query runs against.
    pub(crate) state: &'a EntityRouteServices,
    /// The context branch the query reads.
    pub(crate) target: &'a ContextTarget,
    /// The JSON-LD context the query's terms expand and its answer compacts
    /// under.
    pub(crate) context: &'a AdmittedContext,
    /// The `apiRoot` a wrapper the response `Link` names is served under.
    pub(crate) api_root: &'a ApiRoot,
    /// The representation the response was negotiated to (clause 6.3.4).
    pub(crate) accept: &'a AcceptFormat,
    /// The rendering the request's `Prefer` tokens ask for.
    pub(crate) preferences: RenderingPreferences,
    /// The representation and system attributes the request asked for.
    pub(crate) opts: &'a EntityQueryParametersOptions,
    /// The clause 4.15 filter the request's `Accept-Language` named, written
    /// under when the query names none.
    pub(crate) fallback_language: Option<&'a LanguageFilter>,
    /// The query, as admitted.
    pub(crate) query: &'a AdmittedEntityQuery,
    /// Which binding decoded the query.
    pub(crate) binding: &'a QueryBinding,
    /// The page the query answers with.
    pub(crate) page: &'a QueryPage,
    /// The URI the client addressed.
    pub(crate) uri: &'a HttpUri,
    /// The most bytes the page may render to.
    pub(crate) ceiling: PageByteCeiling,
}

/// A page written, with what its response says beside it.
pub(crate) struct AnsweredPage<'a> {
    /// The written page.
    pub(crate) rendered: RenderedResponse,
    /// The clause 6.3.17 warnings the read collected.
    pub(crate) warnings: Vec<NgsiLdWarning>,
    /// The clause 6.3.13 count of the matches, when asked for.
    pub(crate) total_count: Option<i64>,
    /// Whether the collection continues past the page.
    pub(crate) reach: PageReach,
    /// The first and last identifiers of the page as written, absent when it
    /// is empty.
    pub(crate) boundary: Option<(Identifier, Identifier)>,
    /// What each context source contributed to the map of the request.
    pub(crate) contributions: Vec<SourceContribution>,
    /// The entities this broker holds itself, for the map of the request.
    pub(crate) map_entities: LocalEntitySource<'a>,
    /// How the map is pruned (clause 5.5.9.3).
    pub(crate) page_matches: PageMatches,
}

impl PageAnswering<'_> {
    /// The renderer the page is written under: the negotiated media type, the
    /// request's `Prefer` tokens and representation, and the geometry
    /// selection of a `GeoJSON` page.
    ///
    /// # Errors
    ///
    /// The classified failure of naming the request context in the response.
    pub(crate) async fn renderer(&self) -> Result<ResponseRenderer<'_>, ProblemResponse> {
        Ok(
            ResponseContextSource::new(self.state.entity_query.engine(), self.context, &self.state.context_hosting, self.api_root)
                .start_rendering(self.accept.media_type(), self.preferences, self.opts.render_mode)
                .await
                .with_entity_instance(self.uri)?
                .with_geometry_selection(geometry_selection(self.query)),
        )
    }

    /// The clause 4.15 natural-language filter the page is written under: the
    /// request's own, or the one its `Accept-Language` named.
    pub(crate) fn language_filter(&self) -> Option<&LanguageFilter> {
        self.query.language().or(self.fallback_language)
    }

    /// The response around `answered`, once the Entity Map the request uses
    /// as `map_use` asks is recorded and the posted query its pointers name is
    /// held.
    ///
    /// # Errors
    ///
    /// The classified failure of recording the map or holding the query.
    pub(crate) async fn respond(&self, map_use: EntityMapUse, answered: AnsweredPage<'_>) -> Result<Response, ProblemResponse> {
        let AnsweredPage {
            rendered,
            warnings,
            total_count,
            reach,
            boundary,
            contributions,
            map_entities,
            page_matches,
        } = answered;
        // Table 6.4.3.2-3 and Table 6.23.3.1-1: 201 when an EntityMap has been
        // (re)created.
        let status = if map_use.mints() { StatusCode::CREATED } else { StatusCode::OK };
        let entity_map_uri = record_map_use(&self.state.entity_maps, map_use, contributions, map_entities, page_matches, self.uri).await?;
        let links = self.page.links(total_count, reach, boundary);
        self.binding.hold_for(&links, &self.state.posted_queries).await.with_entity_instance(self.uri)?;
        Ok(query_response(
            rendered,
            QueryCollectionMetadata {
                status,
                warnings,
                total_count,
                entity_map_uri,
            },
            links,
            self.accept.media_type(),
        ))
    }
}

/// The clause 4.5.16.1 rule a `GeoJSON` answer to `query` selects its geometry
/// by: the `geometryProperty` it named and the `datasetId` values it narrowed
/// the instances to.
fn geometry_selection(query: &EntityQueryParameters) -> GeometrySelection<'_> {
    GeometrySelection::new(query.geometry_property.as_ref(), query.dataset_id.as_deref().unwrap_or_default())
}
