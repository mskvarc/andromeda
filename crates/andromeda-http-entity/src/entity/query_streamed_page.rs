//! A page of an entity query written one Entity at a time as the store reads
//! it: a page whose Entities this broker holds alone (no context source
//! returned one), with no `splitEntities` filter decided over a merge and no
//! clause 4.5.23 join to walk from it.
//!
//! The page's heads are read and settled first, so the lookahead head that
//! says whether the collection continues has none of its rows read. The
//! service then hands over the Entities of the kept heads one at a time,
//! compacted and named, and each is written before the next is read. The page
//! writer refuses the Entity that takes the page past its byte ceiling; the
//! refusal drops the read, which closes its connection, so the rest of the
//! page is neither fetched nor rendered, and the request records no Entity Map
//! and holds no posted query.

use crate::{
    entity::{
        ProblemResponse,
        Response,
        query_answering::{AnsweredPage, PageAnswering},
        query_forwarding::ForwardedQueryResults,
        request_entity_map::LocalEntitySource,
    },
    error::EntityResultExt,
    read_rendering::EntityRepresentation,
};
use andromeda_entity::{
    port::page_heads::PageHeads,
    query::{
        entity_versions::VersionRead,
        local_read::LocalRead,
        streamed_page::{AnswerListing, EntityPageFailure, StreamedEntityWriting},
    },
};
use andromeda_entity_map::{recording::PageMatches, reuse::EntityMapUse};
use andromeda_failure_classification::result_limit_failure::classify_result_budget_refusal;
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_http_response::{rendering_page::RenderingEntityPage, unreadable_entity_warning::with_unreadable_entity_warnings};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::projection::expanded_projection::ExpandedProjection;

/// What the local read of a streamed page reads.
pub(crate) struct StreamedRead<'a> {
    /// The local query the page reads.
    pub(crate) local: LocalRead<'a>,
    /// The query the Entity Map lists the request's matches by.
    pub(crate) map_listing: LocalRead<'a>,
    /// The request's clause 4.21 projection, if it narrows any member.
    pub(crate) projection: Option<&'a ExpandedProjection>,
    /// What the context sources answered, if any were asked: none returned an
    /// Entity, so they bring the page their warnings and contributions alone.
    pub(crate) forwarded: Option<ForwardedQueryResults>,
}

/// Answer a page this broker answers alone one Entity at a time, recording
/// the Entity Map as `map_use` asks once the page fits, beside
/// `language_warning`.
///
/// When context sources were asked, the page is answered as their merge
/// answers it: the query's list is applied again to each Entity as it is
/// answered, and the Entities answered are held to the budget the sources
/// were walked under (clause 4.12).
///
/// # Errors
///
/// The classified failure of reading the page, of compacting or naming an
/// Entity, of rendering the negotiated representation, of the page passing
/// its byte ceiling or the merge budget, or of recording the map.
pub(crate) async fn answer_streamed_page(
    answering: &PageAnswering<'_>,
    read: StreamedRead<'_>,
    map_use: EntityMapUse,
    language_warning: Option<NgsiLdWarning>,
) -> Result<Response, ProblemResponse> {
    let StreamedRead {
        local,
        map_listing,
        projection,
        forwarded,
    } = read;
    let service = &answering.state.entity_query;
    let uri = answering.uri;
    let query = service.open_streamed_query(local).await.with_entity_instance(uri)?;
    let (window, count) = answering.page.local_read();
    let PageHeads { heads, total_count, .. } = service
        .page_heads(answering.target, query.compiled(), &window, count)
        .await
        .with_entity_instance(uri)?;
    let (heads, settled) = answering.page.settle_local(heads);
    let (heads, reach, total_count) = answering.page.cut(heads, |head| head.id.as_str(), total_count, settled);

    let representation = EntityRepresentation::new(answering.opts.render_mode, projection);
    let names = service
        .representation_names(representation.mode, answering.context)
        .await
        .with_entity_instance(uri)?;
    let writing = StreamedEntityWriting {
        read: VersionRead {
            id_override: None,
            sys_attrs: answering.opts.sys_attrs,
            dataset_ids: answering.query.dataset_id.as_deref().unwrap_or_default(),
        },
        context: answering.context,
        names: names.as_ref(),
        listing: if forwarded.is_some() {
            AnswerListing::AtAnswer
        } else {
            AnswerListing::AsStored
        },
    };
    let mut page =
        RenderingEntityPage::start(answering.renderer().await?, answering.language_filter(), answering.ceiling, heads.len()).with_entity_instance(uri)?;
    // The read holds its connection until its last Entity is written, so it
    // starts once everything the page is written under is ready.
    let entries = service
        .page_entries(answering.target, query.compiled(), &heads, local.instance_times)
        .await
        .with_entity_instance(uri)?;
    let budget = forwarded.as_ref().map(|results| &results.budget);
    let mut answered: u64 = 0;
    let (mut first, mut last): (Option<Identifier>, Option<Identifier>) = (None, None);
    let written = service
        .write_streamed_page(query, entries, writing, |entity| {
            answered += 1;
            if let Some(budget) = budget {
                budget
                    .admit_collection(answered)
                    .map_err(|exceeded| ProblemResponse::classified(classify_result_budget_refusal(&exceeded), uri.clone()))?;
            }
            page.push(&representation.body(entity)).with_entity_instance(uri)?;
            if first.is_none() {
                first = Some(entity.id.clone()); // clone: the first identifier written bounds the cursor pointer, while the entity is dropped
            }
            last = Some(entity.id.clone()); // clone: the last identifier written bounds the cursor pointer, while the entity is dropped
            Ok(())
        })
        .await;
    let unreadable = match written {
        Ok(unreadable) => unreadable,
        Err(EntityPageFailure::Read(error)) => return Err(error).with_entity_instance(uri),
        Err(EntityPageFailure::Write(problem)) => return Err(problem),
    };
    let rendered = page.finish().with_entity_instance(uri)?;
    let (forwarding_warnings, contributions) = forwarded.map_or_default(|results| (results.warnings, results.contributions));

    answering
        .respond(
            map_use,
            AnsweredPage {
                rendered,
                // Clause 6.3.17: a query evaluated by tag equality because a
                // reached source lacks extended filtering says so.
                warnings: with_unreadable_entity_warnings(forwarding_warnings.into_iter().chain(language_warning).collect(), &unreadable),
                total_count,
                reach,
                boundary: first.zip(last),
                contributions,
                map_entities: LocalEntitySource::queried(service, answering.target, map_listing, None, uri),
                page_matches: PageMatches::PerSource,
            },
        )
        .await
}
