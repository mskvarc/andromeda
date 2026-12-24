//! Query Temporal Evolution of Entities (clause 5.7.4): the matching entities of
//! one page, each rendered one at a time at the page's common clause 6.3.10
//! cut, or read whole first when the page is aggregated or holds a
//! contributed Entity read over its whole window.

use crate::{
    error::TemporalError,
    outcome::TemporalEntityIdOutcome,
    port::{history_reader::ShapeHolders, read_scope::ScopeReach},
    query_reading::QueryReading,
    query_warning_reason::TemporalQueryWarningReason,
    read::rendered_entity::RenderedTemporalEntity,
    service::{TemporalQueryResult, TemporalQueryWarning, TemporalService},
    streamed_page::{SelectedPage, StreamedTemporalPage, TemporalQueryPage},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_compaction::entity_compactor::EntityCompactor;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_document::window_standing::WindowStanding;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    page_window::PageWindow,
    projection::attrs_selection::AttrsAdmission,
    temporal::{compiled::CompiledTemporalQuery, contributed_entities::ContributedEntities, emptied_entity::EmptiedEntity, instance_page::DirectedPage},
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_telemetry::{
    operation::OpenOperation,
    temporal::{self, TemporalOperation},
};
use std::collections::HashMap;

impl TemporalService {
    /// Query the page `window` selects of the temporal entities matching the
    /// given filter and temporal parameters, counting every match when `count`
    /// asks for it (clause 6.3.13).
    ///
    /// The request's terms and `q` target languages are read as `reading`
    /// says.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Request`] when the parameters name an attribute
    /// that is ineligible for a requested aggregation method (clause 5.7.4.4),
    /// [`TemporalError::Validation`] when the instances of an entity disagree
    /// in unit, family or value shape within a period a requested method
    /// cannot combine, whether or not the parameters name the attribute, and
    /// [`TemporalError::Persistence`] when the history cannot be read. A
    /// single entity that fails to render is reported as a warning on the
    /// result rather than failing the query.
    ///
    /// `contributed` names the entities a Context Source contributed a part of
    /// to a split query (clause 5.7.4.4): they are exempt from the value, geo
    /// and scope filters here, and their parts are judged together by
    /// [`TemporalService::settle_split_filters`]. One the response renders
    /// from its merged instances is selected but not rendered here.
    pub async fn query(
        &self,
        target: &ContextTarget,
        params: &AdmittedTemporalRequest,
        window: &PageWindow,
        count: CountPolicy,
        reading: QueryReading<'_>,
        contributed: ContributedEntities,
    ) -> Result<TemporalQueryResult, TemporalError> {
        self.query_page(target, params, window, count, reading, contributed)
            .await?
            .collected()
            .await?
            .decided_alone()
    }

    /// Query the page `window` selects, as [`TemporalService::query`] does,
    /// answering it one Entity at a time when nothing about it needs the page
    /// whole first.
    ///
    /// When a Context Source answered the query, as `contributed` says, or may
    /// hold the values its aggregates are grouped by, an entity whose aggregates this broker's part alone refuses is handed to
    /// the merge in [`TemporalQueryResult::refused`] instead of refusing the
    /// query here.
    ///
    /// # Errors
    ///
    /// As for [`TemporalService::query`]; the failures of reading the history
    /// of a page answered one Entity at a time arrive with its Entities.
    pub async fn query_page(
        &self,
        target: &ContextTarget,
        params: &AdmittedTemporalRequest,
        window: &PageWindow,
        count: CountPolicy,
        reading: QueryReading<'_>,
        contributed: ContributedEntities,
    ) -> Result<TemporalQueryPage, TemporalError> {
        let timer = temporal::start(TemporalOperation::Query);
        match self.open_page(target, params, window, count, reading, contributed).await {
            Ok(TemporalQueryPage::Streamed(mut page)) => {
                page.timing = Some(OpenOperation::of(timer));
                Ok(TemporalQueryPage::Streamed(page))
            }
            opened @ (Ok(TemporalQueryPage::Assembled(_)) | Err(_)) => {
                timer.finish_result(&opened);
                opened
            }
        }
    }

    /// Select the page `window` selects and open it: its history read whole
    /// and rendered, or opened for its Entities to be read one at a time.
    ///
    /// # Errors
    ///
    /// As for [`TemporalService::query_page`].
    async fn open_page(
        &self,
        target: &ContextTarget,
        params: &AdmittedTemporalRequest,
        window: &PageWindow,
        count: CountPolicy,
        reading: QueryReading<'_>,
        contributed: ContributedEntities,
    ) -> Result<TemporalQueryPage, TemporalError> {
        let context = reading.context;
        let mut compiled = self.compile_temporal_query(params, reading, AttrsAdmission::ReifiedScopeAdmitted).await?;
        compiled.contributed = contributed;
        let compiled = compiled;

        let scope = self.reader.read_scope(target, ScopeReach::Every).await?;
        self.ensure_requested_attributes_aggregable(&scope, &compiled, ShapeHolders::Selected, compiled.contributed.source_answers())
            .await?;
        // Clause 5.5.9.1: the identifier page is read one entity past the
        // window, so whether the collection continues is known before any
        // history is read, and only the page's own entities are read.
        let read_window = window.with_lookahead();
        let TemporalEntityIdOutcome {
            entity_ids,
            total: total_count,
        } = self.reader.query_entity_ids(&scope, &compiled, &read_window, count).await?;
        let (entity_ids, reach) = window.settle(entity_ids);
        let (entity_ids, rendered_merged): (Vec<Identifier>, Vec<Identifier>) =
            entity_ids.into_iter().partition(|entity_id| compiled.contributed.renders_locally(entity_id));

        // One batch read of the temporal catalogue, which owns the entity types
        // (clauses 4.5.1 and 4.5.6) and answers for entities whose current
        // state a clause 5.6.6 deletion has already removed.
        let entity_types = self.reader.entity_types(&scope, &entity_ids).await?;
        let selected = SelectedPage {
            entity_ids,
            rendered_merged,
            entity_types,
            total_count,
            reach,
        };
        match page_reading(&compiled, &selected.entity_ids) {
            PageReading::Uncut => {
                let history = self.reader.read_page_history(&scope, &selected.entity_ids, &compiled).await?;
                Ok(TemporalQueryPage::Streamed(Box::new(StreamedTemporalPage::new(
                    history,
                    compiled,
                    selected,
                    None,
                    HashMap::new(),
                ))))
            }
            PageReading::Cut(directed) => {
                let page = self.open_cut_page(&scope, compiled, selected, directed).await?;
                Ok(TemporalQueryPage::Streamed(Box::new(page)))
            }
            PageReading::Assembled => {
                let compactor = self.engine().compactor(context);
                let compactor = EntityCompactor::new(&compactor);
                let assembled = self.assembled_page(&scope, compiled, selected, &compactor).await?;
                Ok(TemporalQueryPage::Assembled(Box::new(assembled)))
            }
        }
    }
}

/// How a page of a temporal query is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageReading {
    /// One Entity at a time, no stream of the page being cut (clause 6.3.10).
    Uncut,
    /// One Entity at a time, at the common cut its streams' edges settle
    /// before any value is read, every stream walked as the page given.
    Cut(DirectedPage),
    /// Read and rendered whole: aggregated, or holding the local part of a
    /// contributed Entity read over its whole window.
    Assembled,
}

/// How the page of `entity_ids` is read: an instance page holding no local
/// part of a contributed Entity read over its whole window streams its
/// Entities, at a common cut when its instance page has a direction and it
/// holds an Entity whose streams the cut could end.
fn page_reading(compiled: &CompiledTemporalQuery, entity_ids: &[Identifier]) -> PageReading {
    if compiled.representation.format.is_aggregated() || entity_ids.iter().any(|entity_id| compiled.contributed.reads_whole_window(entity_id)) {
        return PageReading::Assembled;
    }
    match compiled.instances.page.directed() {
        Some(directed) if !entity_ids.is_empty() => PageReading::Cut(directed),
        Some(_) | None => PageReading::Uncut,
    }
}

/// Whether the rendered entity is part of the result set.
///
/// Stage one selected it by its Attribute instances in the window (clause
/// 5.7.4.4), so what the read holds of it says nothing of whether it has any. One
/// the page's common cut emptied is part of it: its history continues on the next
/// page. So is one the projection or the filters leave the Scope in force when the
/// window opens alone, and one a step after the selection emptied, as `emptied`
/// says: stage one selected both over the instances those steps then leave out.
/// One without a type is no such entity: the catalogue records it no more, so
/// it was deleted since it was selected.
///
/// An Entity the projection would reduce to no member at all was never
/// selected (`EntitySelection::projected_members`), so none is left out here
/// for it, after the page was cut.
pub(crate) fn answers(rendered: &RenderedTemporalEntity, emptied: EmptiedEntity) -> bool {
    match (rendered.standing, emptied) {
        (WindowStanding::Data, EmptiedEntity::LeftOut | EmptiedEntity::Answered) => true,
        (WindowStanding::ScopeInForce, EmptiedEntity::LeftOut | EmptiedEntity::Answered) | (WindowStanding::Nothing, EmptiedEntity::Answered) => {
            rendered.history.names_a_type()
        }
        (WindowStanding::Nothing, EmptiedEntity::LeftOut) => false,
    }
}

/// Settle one entity of a temporal query: its representation, nothing, or a
/// warning.
///
/// One entity that cannot be read or rendered degrades the result set rather
/// than the query (the rest of the matches still answer), except for a failure
/// that refuses the read ([`TemporalError::refuses_the_read`]), which ends the
/// whole operation rather than dropping one entity from it.
///
/// # Errors
///
/// Returns the failure of the entity that refuses the read.
pub(crate) fn settle_entity(
    entity_id: Identifier,
    outcome: Result<RenderedTemporalEntity, TemporalError>,
    warnings: &mut Vec<TemporalQueryWarning>,
) -> Result<Option<RenderedTemporalEntity>, TemporalError> {
    match outcome {
        Ok(rendered) => Ok(Some(rendered)),
        Err(error) if error.refuses_the_read() => Err(error),
        Err(error) => {
            tracing::warn!(error = %error, entity_id = %entity_id, "Failed to render the temporal evolution of an entity");
            warnings.push(TemporalQueryWarning {
                entity_id, // moved: the warning owns the identifier this entity finished with
                reason: TemporalQueryWarningReason::Unrenderable(error),
            });
            Ok(None)
        }
    }
}
