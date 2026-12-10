//! Query Temporal Evolution of Entities (clause 5.7.4): the matching entities of
//! one page, each rendered at the page's common clause 6.3.10 cut, or one at a
//! time when no stream of the page can be cut.

use crate::{
    error::TemporalError,
    outcome::TemporalEntityIdOutcome,
    port::{history_reader::ShapeHolders, read_scope::ScopeReach},
    query_reading::QueryReading,
    query_warning_reason::TemporalQueryWarningReason,
    read::{
        dataset_step::DatasetStep,
        rendered_entity::{HistoryPresence, RenderedTemporalEntity},
    },
    service::{TemporalQueryResult, TemporalQueryWarning, TemporalService},
    streamed_page::{SelectedPage, StreamedTemporalPage, TemporalQueryPage},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_compaction::entity_compactor::EntityCompactor;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    page_window::PageWindow,
    projection::attrs_selection::AttrsAdmission,
    temporal::{compiled::CompiledTemporalQuery, contributed_entities::ContributedEntities},
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_telemetry::{
    operation::OpenOperation,
    temporal::{self, TemporalOperation},
};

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
    /// and [`TemporalError::Persistence`]
    /// when the history cannot be read. A single entity that fails to render is reported as a warning
    /// on the result rather than failing the query.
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
        self.query_page(target, params, window, count, reading, contributed).await?.collected().await
    }

    /// Query the page `window` selects, as [`TemporalService::query`] does,
    /// answering it one Entity at a time when nothing about it needs the page
    /// whole first.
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
        self.ensure_requested_attributes_aggregable(&scope, &compiled, ShapeHolders::Selected).await?;
        // Clause 5.5.9.1: the identifier page is read one entity past the
        // window, so whether the collection continues is known before any
        // history is read, and only the page's own entities are read.
        let read_window = window.with_lookahead();
        let TemporalEntityIdOutcome {
            entity_ids,
            total: total_count,
        } = self.reader.query_entity_ids(&scope, &compiled, &read_window, count).await?;
        let (entity_ids, reach) = window.settle(entity_ids);
        let entity_ids: Vec<Identifier> = entity_ids
            .into_iter()
            .filter(|entity_id| compiled.contributed.renders_locally(entity_id))
            .collect();

        // One batch read of the temporal catalogue, which owns the entity types
        // (clauses 4.5.1 and 4.5.6) and answers for entities whose current
        // state a clause 5.6.6 deletion has already removed.
        let entity_types = self.reader.entity_types(&scope, &entity_ids).await?;
        let selected = SelectedPage {
            entity_ids,
            entity_types,
            total_count,
            reach,
        };
        if reads_one_entity_at_a_time(&compiled, &selected.entity_ids) {
            let history = self.reader.read_page_history(&scope, &selected.entity_ids, &compiled).await?;
            return Ok(TemporalQueryPage::Streamed(Box::new(StreamedTemporalPage::new(history, compiled, selected))));
        }
        let compactor = self.engine.compactor(context);
        let compactor = EntityCompactor::new(&compactor);
        let assembled = self.assembled_page(&scope, compiled, selected, &compactor).await?;
        Ok(TemporalQueryPage::Assembled(Box::new(assembled)))
    }
}

/// Whether the page of `entity_ids` is read one Entity at a time: an instance
/// page no stream of which can be cut (clause 6.3.10), holding no local part
/// of a contributed Entity read over its whole window.
fn reads_one_entity_at_a_time(compiled: &CompiledTemporalQuery, entity_ids: &[Identifier]) -> bool {
    !compiled.representation.format.is_aggregated()
        && compiled.instances.page.direction().is_none()
        && !entity_ids.iter().any(|entity_id| compiled.contributed.reads_whole_window(entity_id))
}

/// Whether the rendered entity is part of the result set.
///
/// An entity the window selects no history for is simply not part of the
/// result set. One the page's common cut emptied is: its history continues on
/// the next page. So is one only the `datasetId` parameter emptied: clause
/// 5.7.4.4 applies it at step S8, after stage one selected the entity, and S8
/// removes "all Attributes without remaining Attribute instances", never the
/// Entity.
///
/// Clause 5.7.4.5 reduces "every Entity within the payload body" to the
/// members the projection defines. An Entity it would reduce to none of them
/// was never selected (`EntitySelection::projected_members`), so none is left
/// out here, after the page was cut.
pub(crate) fn answers(rendered: &RenderedTemporalEntity, dataset_step: DatasetStep) -> bool {
    rendered.presence == HistoryPresence::Present || dataset_step == DatasetStep::Present
}

/// Settle one entity of a temporal query: its representation, nothing, or a
/// warning.
///
/// One entity that cannot be read or rendered degrades the result set rather
/// than the query (the rest of the matches still answer), except for a
/// `TooManyResults` (403), which refuses the whole operation rather than
/// dropping one entity from it.
///
/// # Errors
///
/// Returns the [`TemporalError::TooManyResults`] the entity raised.
pub(crate) fn settle_entity(
    entity_id: Identifier,
    outcome: Result<RenderedTemporalEntity, TemporalError>,
    warnings: &mut Vec<TemporalQueryWarning>,
) -> Result<Option<RenderedTemporalEntity>, TemporalError> {
    match outcome {
        Ok(rendered) => Ok(Some(rendered)),
        Err(error @ TemporalError::TooManyResults { .. }) => Err(error),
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
