//! A page of Query Temporal Evolution of Entities (clause 5.7.4) read and
//! rendered whole: its streams cut at one instant common to every Entity of
//! the page (clause 6.3.10), its aggregates cut at one period boundary, and
//! the local parts of the contributed Entities read over their whole window.

use crate::{
    error::TemporalError,
    port::read_scope::TemporalReadScope,
    read::{
        aggregated_page::{AggregationRendering, EntityAggregationPage, render_aggregation_page, settle_aggregation_pages},
        query::{answers, settle_entity},
        rendered_entity::{RenderedTemporalEntity, render_history_page},
        unread_entity::UnreadEntity,
    },
    refused_part::RefusedPart,
    service::{TemporalQueryResult, TemporalQueryWarning, TemporalService},
    streamed_page::SelectedPage,
};
use andromeda_ngsi_ld_compaction::{entity_compactor::EntityCompactor, name_compaction::NameCompaction};
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_query::{
    projection::expanded_projection::ExpandedProjection,
    temporal::{
        compiled::CompiledTemporalQuery,
        emptied_entity::EmptiedEntity,
        grouping::compiled_grouping::CompiledGrouping,
        instance_page::InstancePage,
        source_answers::SourceAnswers,
    },
};
use chrono::{DateTime, Utc};
use std::collections::HashMap;

impl TemporalService {
    /// Read and render the whole of the page `selected` names, each Entity at
    /// the page's common cut.
    ///
    /// # Errors
    ///
    /// As for [`TemporalService::query`].
    pub(crate) async fn assembled_page(
        &self,
        scope: &TemporalReadScope<'_>,
        compiled: CompiledTemporalQuery,
        selected: SelectedPage,
        compactor: &EntityCompactor<'_>,
    ) -> Result<TemporalQueryResult, TemporalError> {
        let SelectedPage {
            entity_ids,
            rendered_merged,
            entity_types,
            total_count,
            reach,
        } = selected;
        let emptied = EmptiedEntity::of(&compiled);
        let mut warnings = Vec::new();
        let mut refused = Vec::new();
        let (rendered, whole_windows) = if compiled.representation.format.is_aggregated() {
            let names = compactor.names().await?;
            let pages = self.read_aggregation_pages(scope, entity_ids, &compiled, names).await?;
            let pages = settle_unread_aggregates(pages, refusals_of(&compiled), &mut warnings, &mut refused)?;
            let aggregated = self.render_aggregated_pages(pages, &compiled, &entity_types, names, &mut warnings)?;
            (aggregated, Vec::new())
        } else {
            let (whole_ids, paged_ids): (Vec<Identifier>, Vec<Identifier>) =
                entity_ids.into_iter().partition(|entity_id| compiled.contributed.reads_whole_window(entity_id));
            let paged = self.render_instance_pages(scope, paged_ids, &compiled, &entity_types, &mut warnings).await?;
            let whole = self.render_whole_windows(scope, whole_ids, &compiled, &entity_types, &mut warnings).await?;
            (paged, whole)
        };

        let mut entities = Vec::with_capacity(rendered.len() + whole_windows.len());
        let mut cut = None;
        let mut overall_min: Option<DateTime<Utc>> = None;
        let mut overall_max: Option<DateTime<Utc>> = None;
        for rendered in rendered {
            if !answers(&rendered, emptied) {
                continue;
            }
            cut = cut.or(rendered.cut);
            if let Some((min_t, max_t)) = rendered.time_range {
                overall_min = Some(overall_min.map_or(min_t, |seen: DateTime<Utc>| seen.min(min_t)));
                overall_max = Some(overall_max.map_or(max_t, |seen: DateTime<Utc>| seen.max(max_t)));
            }
            entities.push(rendered.history);
        }
        // A whole window is cut once its entity's parts are merged, so it
        // takes no part in the cut or in the instants the range reports.
        entities.extend(
            whole_windows
                .into_iter()
                .filter(|rendered| answers(rendered, emptied))
                .map(|rendered| rendered.history),
        );

        let any_truncated = cut.is_some();
        let range = cut.map(|cut| cut.range(compiled.window.interval, overall_min.zip(overall_max)));

        Ok(TemporalQueryResult {
            entities,
            rendered_merged,
            total_count,
            reach,
            any_truncated,
            range,
            warnings,
            refused,
            page: compiled.instances.page,
            projection: compiled.projection,
        })
    }

    /// Read every instance of the window of each of `entity_ids`, past the
    /// page `compiled` asks for, and of every Attribute. They are the local
    /// parts of the contributed entities whose merged instances are narrowed,
    /// projected, bounded and paged once every part is merged (clauses 5.7.4.4
    /// and 5.7.4.5).
    ///
    /// # Errors
    ///
    /// As for [`TemporalService::render_instance_pages`].
    async fn render_whole_windows(
        &self,
        scope: &TemporalReadScope<'_>,
        entity_ids: Vec<Identifier>,
        compiled: &CompiledTemporalQuery,
        entity_types_map: &HashMap<Identifier, Vec<EntityTypeName>>,
        warnings: &mut Vec<TemporalQueryWarning>,
    ) -> Result<Vec<RenderedTemporalEntity>, TemporalError> {
        if entity_ids.is_empty() {
            return Ok(Vec::new());
        }
        // clone: the page's own read keeps the query's page, and the whole windows are read under a copy paging and projecting nothing
        let mut whole = compiled.clone();
        whole.instances.page = InstancePage::Whole;
        whole.projection = ExpandedProjection::default();
        let whole = whole;
        self.render_instance_pages(scope, entity_ids, &whole, entity_types_map, warnings).await
    }

    /// Render the aggregated page read of every entity of the response at the
    /// response's common cut.
    ///
    /// Clause 6.3.10: one response carries one `Content-Range`, so every
    /// entity of the page is cut at the same period boundary, and an absent
    /// period is one whole range for the whole response (clause 4.5.19.1).
    /// Every page is read before any is rendered, because the cut depends on
    /// all of them.
    ///
    /// # Errors
    ///
    /// Returns the [`TemporalError::TooManyResults`] an entity raised.
    fn render_aggregated_pages(
        &self,
        mut pages: Vec<EntityAggregationPage>,
        compiled: &CompiledTemporalQuery,
        entity_types_map: &HashMap<Identifier, Vec<EntityTypeName>>,
        names: &NameCompaction,
        warnings: &mut Vec<TemporalQueryWarning>,
    ) -> Result<Vec<RenderedTemporalEntity>, TemporalError> {
        let cut = settle_aggregation_pages(compiled, &mut pages)?;
        let rendering = AggregationRendering {
            compiled,
            names,
            max_groups: self.limits.aggregation_grouping_max_groups,
            cut,
        };
        let mut rendered = Vec::with_capacity(pages.len());
        for page in pages {
            let entity_types = entity_types_map.get(&page.entity_id).map_or_default(Vec::as_slice);
            // clone: the page is moved into the render, and a failure still names its entity.
            let entity_id = page.entity_id.clone();
            let outcome = render_aggregation_page(page, entity_types, rendering);
            rendered.extend(settle_entity(entity_id, outcome, warnings)?);
        }
        Ok(rendered)
    }

    /// Read the instance page of every entity of the response in one read,
    /// then render each at the response's common cut.
    ///
    /// Clause 6.3.10: one response carries one `Content-Range`, so every
    /// entity of the page is cut at the same instant. Every page is read
    /// before any is rendered, because the cut depends on all of them.
    ///
    /// # Errors
    ///
    /// Returns the [`TemporalError::TooManyResults`] an entity or the common
    /// cut raised, or the failure of the read itself.
    async fn render_instance_pages(
        &self,
        scope: &TemporalReadScope<'_>,
        entity_ids: Vec<Identifier>,
        compiled: &CompiledTemporalQuery,
        entity_types_map: &HashMap<Identifier, Vec<EntityTypeName>>,
        warnings: &mut Vec<TemporalQueryWarning>,
    ) -> Result<Vec<RenderedTemporalEntity>, TemporalError> {
        let mut pages = Vec::with_capacity(entity_ids.len());
        for read in self.read_history_pages(scope, entity_ids, compiled).await? {
            match read {
                Ok(page) => pages.push(page),
                Err(UnreadEntity { entity_id, error }) => {
                    settle_entity(entity_id, Err(*error), warnings)?;
                }
            }
        }
        let cut = self.common_page_cut(compiled, &pages)?;
        let mut rendered = Vec::with_capacity(pages.len());
        for page in pages {
            let entity_types = entity_types_map.get(&page.entity_id).map_or_default(Vec::as_slice);
            // clone: the page is moved into the render, and a failure still names its entity.
            let entity_id = page.entity_id.clone();
            let outcome = render_history_page(page, entity_types, compiled, cut);
            rendered.extend(settle_entity(entity_id, outcome, warnings)?);
        }
        Ok(rendered)
    }
}

/// Who decides on an entity whose instances held here disagree within a period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusals {
    /// This read: nothing held elsewhere can change them.
    Final,
    /// The caller, once it knows what the Context Sources hold: another part of
    /// the entity (clause 5.7.4.4), or the values and the Scope its groups are
    /// keyed by.
    LeftToTheMerge,
}

/// Who decides on the refusals of the read `compiled` states.
fn refusals_of(compiled: &CompiledTemporalQuery) -> Refusals {
    let keyed = compiled
        .representation
        .grouping
        .as_ref()
        .is_some_and(CompiledGrouping::keys_on_what_was_in_effect);
    match compiled.contributed.source_answers() {
        SourceAnswers::Absent | SourceAnswers::Silent if !keyed => Refusals::Final,
        SourceAnswers::Absent | SourceAnswers::Silent | SourceAnswers::Held => Refusals::LeftToTheMerge,
    }
}

/// The aggregated pages of `read` that read back.
///
/// An entity whose instances disagree within a period goes to `refused` when
/// `refusals` leaves it to the merge; any other failure settles as
/// [`settle_entity`] says.
///
/// # Errors
///
/// Returns the failure of an entity that refuses the read.
fn settle_unread_aggregates(
    read: Vec<Result<EntityAggregationPage, UnreadEntity>>,
    refusals: Refusals,
    warnings: &mut Vec<TemporalQueryWarning>,
    refused: &mut Vec<RefusedPart>,
) -> Result<Vec<EntityAggregationPage>, TemporalError> {
    let mut pages = Vec::with_capacity(read.len());
    for page in read {
        match page {
            Ok(page) => pages.push(page),
            Err(UnreadEntity { entity_id, error }) if refusals == Refusals::LeftToTheMerge && error.refuses_the_aggregate() => {
                refused.push(RefusedPart { entity_id, error: *error });
            }
            Err(UnreadEntity { entity_id, error }) => {
                settle_entity(entity_id, Err(*error), warnings)?;
            }
        }
    }
    Ok(pages)
}
