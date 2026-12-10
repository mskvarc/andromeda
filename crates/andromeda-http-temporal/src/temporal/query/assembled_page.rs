//! A page of a temporal query answered whole: the local read merged with what
//! the context sources contributed, cut, and the clause 4.5.23 join walked
//! from it, before any Entity is written.

use crate::{
    error::TemporalResultExt,
    join::apply_temporal_join,
    temporal::{
        ProblemResponse,
        Response,
        query::answered_page::{PageOutline, QueryAnswering},
    },
    temporal_answer::matched_histories,
};
use andromeda_entity_map::reuse::EntityMapUse;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::projection::expanded_projection::ExpandedProjection;
use andromeda_ngsi_ld_render::{response::ResponseRenderer, structural_projection::StructuralProjection};

/// Answer the page's own `entities` under `answering`, written by `rendering`
/// under `projection` and described by `outline`, recording the Entity Map
/// `map_use` asks for once the page fits.
///
/// # Errors
///
/// The classified failure of compacting the histories, of walking the join, of
/// rendering the negotiated representation, of the page passing its byte
/// ceiling, or of recording the map.
pub(super) async fn answer_assembled_page(
    answering: QueryAnswering<'_>,
    rendering: ResponseRenderer<'_>,
    entities: Vec<TemporalHistory>,
    projection: &ExpandedProjection,
    outline: PageOutline,
    map_use: EntityMapUse,
) -> Result<Response, ProblemResponse> {
    let read = answering.read;
    let uri = answering.uri;
    // Join mode (clause 4.5.23) is parsed at the query boundary. `@none` and an
    // absent `join` retrieve no linked entity at all, so neither reaches the
    // traversal. The join runs after forwarding and after the `splitEntities`
    // filters were decided over the merge, so the roots it walks are the ones
    // the client will actually be shown.
    // Clause 6.3.13 counts the matches the query returned, which the linked
    // entities are not: they accompany the result set rather than belonging to
    // it. Counting before the flat join appends is what keeps `count` and the
    // 206 decision about the roots alone. The join also resolves before
    // EntityMap creation so a requested map can include the linked ids
    // (spec 5.5.14, 5.7.4.4).
    // The histories are compacted under the request context once every holder's
    // part has been merged into them (clause 5.7.3); the join then reads the
    // compact roots.
    let bodies = read.compacted(entities).await.with_instance(uri)?;
    let (resolved, warnings) = apply_temporal_join(read, &bodies, outline.warnings).await.with_instance(uri)?;
    let linked_ids = resolved.linked_ids();
    let plan = resolved.plan();
    let answer = matched_histories(&bodies, plan.as_ref(), Some(StructuralProjection::from(projection)));
    let rendered = answer.render(rendering, read.params, answering.ceiling, uri)?;
    answering.respond(rendered, PageOutline { warnings, ..outline }, linked_ids, map_use).await
}
