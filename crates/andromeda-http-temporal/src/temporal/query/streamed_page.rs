//! A page of a temporal query written one Entity at a time as the store reads
//! it: a page this broker answers alone (no context source returned an Entity
//! and none contributed to a split query), with no clause 4.5.23 join to walk
//! from it. A page whose streams are cut at a common instant carries the
//! status, `Content-Range` and continuation its cut settled before its first
//! Entity was read (clause 6.3.10).
//!
//! Each Entity is compacted and written before the next is read. The page
//! writer refuses the Entity that takes the page past its byte ceiling; the
//! refusal drops the read, which closes its connection, so the rest of the
//! page is neither fetched nor rendered, and the request records no Entity Map
//! and holds no posted query.

use crate::{
    error::TemporalResultExt,
    temporal::{
        ProblemResponse,
        Response,
        collect_temporal_warnings,
        query::{
            answered_page::{PageOutline, QueryAnswering},
            forwarding::ForwardedHistory,
            in_effect_gathering::InEffectGathering,
            local_match_count,
            unread_entities,
        },
    },
    temporal_answer::start_temporal_page,
};
use andromeda_entity_map::reuse::EntityMapUse;
use andromeda_federation::{entity_result::temporal_contributions_of, outcome::ForwardedTemporalEntities};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_http_response::unreadable_entity_warning::{UnreadableEntity, with_unreadable_entity_warnings};
use andromeda_linked_retrieval::join::RetrievingJoin;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::temporal::contributed_entities::ContributedEntities;
use andromeda_ngsi_ld_render::{response::ResponseRenderer, structural_projection::StructuralProjection, temporal::temporal_response::TemporalRoot};
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use andromeda_temporal::streamed_page::StreamedTemporalPage;

/// Whether this broker answers the page alone: no source returned an Entity
/// (clause 5.5.9) or stopped short of the window (clause 6.3.10), none contributed to a split query (clause 5.7.4.4), and no
/// clause 4.5.23 join walks from the page, so nothing is merged into it.
pub(super) fn answers_alone(
    forwarded: Option<&ForwardedHistory>,
    in_effect: Option<&InEffectGathering>,
    contributed: &ContributedEntities,
    params: &TemporalQueryParameters,
) -> bool {
    !forwarded.is_some_and(|history| history.holds_remote_entities() || history.sources.iter().any(ForwardedTemporalEntities::says_where_it_stops))
        && in_effect.is_none()
        && contributed.is_empty()
        && RetrievingJoin::from_mode(params.join).is_none()
}

/// Answer `page` one Entity at a time under `answering`, written under
/// `rendering`, beside what the context sources `forwarded` answered and
/// `language_warning`, recording the Entity Map `map_use` asks for once the
/// page fits.
///
/// # Errors
///
/// The classified failure of reading the page, of compacting an Entity, of
/// rendering the negotiated representation, of the page passing its byte
/// ceiling, or of recording the map.
pub(super) async fn answer_streamed_page(
    answering: QueryAnswering<'_>,
    rendering: ResponseRenderer<'_>,
    mut page: Box<StreamedTemporalPage>,
    map_use: EntityMapUse,
    sources: AnsweringSources,
) -> Result<Response, ProblemResponse> {
    let uri = answering.uri;
    let read = answering.read;
    let total_count = local_match_count(page.total_count()).with_instance(uri)?;
    let reach = page.reach();
    let range = page.range();
    let mut writer = start_temporal_page(rendering, read.params, answering.ceiling, page.members()).with_instance(uri)?;
    let mut boundary: Option<(Identifier, Identifier)> = None;
    let written = read
        .service
        .write_streamed_page(&mut page, read.context, read.params.written_system_times(), |body, projection| {
            writer.push(&TemporalRoot::new(body, Some(StructuralProjection::from(projection))))?;
            // clone: the boundary a cursor pointer walks from outlives the written body.
            let written = body.id().clone();
            boundary = Some(match boundary.take() {
                Some((first, _)) => (first, written),
                // clone: the page's first Entity is also its last until another is written.
                None => (written.clone(), written),
            });
            Ok(())
        })
        .await;
    written.with_instance(uri)?;
    let rendered = writer.finish().with_instance(uri)?;
    let AnsweringSources { forwarded, language_warning } = sources;
    let (mut warnings, contributions) = forwarded.map_or_default(|history| {
        (
            collect_temporal_warnings(&history.sources),
            temporal_contributions_of(&history.sources).collect(),
        )
    });
    // Clause 6.3.17: a query evaluated by tag equality because a reached
    // source lacks extended filtering says so.
    warnings.extend(language_warning);
    let warnings = with_unreadable_entity_warnings(warnings, unread_entities(page.warnings()).map(UnreadableEntity::LeftOut));
    let outline = PageOutline {
        warnings,
        total_count,
        range,
        reach,
        boundary,
        contributions,
    };
    answering.respond(rendered, outline, Vec::new(), map_use).await
}

/// What the context sources and the language negotiation brought a page this
/// broker answers alone.
pub(super) struct AnsweringSources {
    /// What the context sources answered, if any were asked: none returned an
    /// Entity, so they bring the page their warnings and contributions alone.
    pub(super) forwarded: Option<ForwardedHistory>,
    /// The clause 6.3.17 warning of a query evaluated by tag equality.
    pub(super) language_warning: Option<NgsiLdWarning>,
}
