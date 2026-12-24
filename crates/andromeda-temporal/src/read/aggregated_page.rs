//! Reading the aggregated representation of the entities of one response and
//! cutting it at one period boundary (clauses 4.5.19 and 6.3.10).
//!
//! Every attribute stream is paged by whole periods on its own, and one
//! response carries one `Content-Range`, so every entity of a response is read
//! before any is rendered: the cut is the earliest period boundary any stream
//! of any of them was cut at, and the whole-range period an absent
//! `aggrPeriodDuration` asks for reads the same for every stream of the
//! response (clause 4.5.19.1). Where a Context Source answered the query too,
//! these entities are not all of the response, and each keeps the range of its
//! own instants for the merge to close. On a grid of whole months the cut ends on a
//! boundary that lays the grid from the anchor, so a continuation opening there
//! lays the same grid. A grid mixing months with days or time has no such
//! boundary: its pages are served whole, and refused when they exceed the page
//! budget.

use crate::{
    entity_type_key::name_entity_type,
    error::TemporalError,
    group_naming::GroupNaming,
    grouping_depth::grouping_depth,
    port::{history_reader::TemporalAggregationOutcome, read_scope::TemporalReadScope},
    read::{owed_streams::owed_apart, rendered_entity::RenderedTemporalEntity, response_cut::ResponseCut, unread_entity::UnreadEntity},
    result_bound::ResultBound,
    service::TemporalService,
};
use andromeda_ngsi_ld_compaction::{aggregated_entity::aggregated_entity, name_compaction::NameCompaction};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{
    aggregation_row::TemporalAggregationRow,
    temporal_document::window_standing::WindowStanding,
    temporal_history::TemporalHistory,
};
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, instance_page::InstancePage, period_grid::PeriodGrid, source_answers::SourceAnswers};
use andromeda_ngsi_ld_render::temporal::{page_cut::PageCut, period_cut::period_time_range, whole_range::WholeRange};
use chrono::{DateTime, Utc};
use std::{
    collections::{HashMap, HashSet},
    slice,
};

/// One entity's aggregated periods as its page read them, before the
/// response's common cut is applied.
#[derive(Debug)]
pub(crate) struct EntityAggregationPage {
    /// The entity the periods belong to.
    pub(crate) entity_id: Identifier,
    /// The periods the page kept of every stream.
    pub(crate) rows: Vec<TemporalAggregationRow>,
    /// The instant the periods were laid from, `None` when none was read.
    origin: Option<DateTime<Utc>>,
    /// What the periods have of the window, judged before the cut: an entity the
    /// cut emptied continues on the next page. A period is of Attribute instances,
    /// and no Scope is among them.
    standing: WindowStanding,
}

impl EntityAggregationPage {
    /// The periods `rows` the page of `entity_id` read, laid from `origin`.
    pub(crate) const fn read(entity_id: Identifier, rows: Vec<TemporalAggregationRow>, origin: Option<DateTime<Utc>>) -> EntityAggregationPage {
        let standing = if rows.is_empty() { WindowStanding::Nothing } else { WindowStanding::Data };
        EntityAggregationPage {
            entity_id,
            rows,
            origin,
            standing,
        }
    }

    /// This page and `other`, the page of other streams of the same entity, whose
    /// periods lie on the same grid.
    fn beside(mut self, other: EntityAggregationPage) -> EntityAggregationPage {
        self.rows.extend(other.rows);
        EntityAggregationPage::read(self.entity_id, self.rows, self.origin.or(other.origin))
    }

    /// What the periods have of the window.
    pub(crate) const fn standing(&self) -> WindowStanding {
        self.standing
    }
}

impl TemporalService {
    /// Read the page of one entity's aggregated periods the compiled query
    /// selects, their groups named by `names`.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the aggregation cannot be read or a
    /// group spans inputs a requested method cannot.
    pub(crate) async fn read_aggregation_page(
        &self,
        scope: &TemporalReadScope<'_>,
        entity_id: &Identifier,
        compiled: &CompiledTemporalQuery,
        names: &NameCompaction,
    ) -> Result<EntityAggregationPage, TemporalError> {
        let mut read = self
            .reader
            .query_entities_aggregation(scope, slice::from_ref(entity_id), compiled, GroupNaming::of(names, compiled))
            .await?;
        aggregation_page(entity_id.clone(), read.remove(entity_id)).map_err(|unread| *unread.error)
    }

    /// Read the page of one entity's aggregated periods as
    /// [`TemporalService::read_aggregation_page`] does, the streams owed different
    /// numbers of instances each aggregated over their own.
    ///
    /// # Errors
    ///
    /// As for [`TemporalService::read_aggregation_page`], and an owed Attribute whose
    /// name is no IRI.
    pub(crate) async fn read_owed_aggregation_page(
        &self,
        scope: &TemporalReadScope<'_>,
        entity_id: &Identifier,
        compiled: &CompiledTemporalQuery,
        names: &NameCompaction,
    ) -> Result<EntityAggregationPage, TemporalError> {
        let mut read: Option<EntityAggregationPage> = None;
        for (owed, instances) in owed_apart(&compiled.instances)? {
            // clone: every part is read under the filters and the representation of the whole
            let mut part = compiled.clone();
            part.instances = instances;
            part.instances.page = self.instance_page(Some(owed), &part.representation);
            let part = self.read_aggregation_page(scope, entity_id, &part, names).await?;
            read = Some(match read {
                None => part,
                Some(held) => held.beside(part),
            });
        }
        match read {
            Some(page) => Ok(page),
            None => self.read_aggregation_page(scope, entity_id, compiled, names).await,
        }
    }

    /// Read the page of aggregated periods of each of `entity_ids` the
    /// compiled query selects, in one read and in their order, their groups
    /// named by `names`, each the page or the failure that kept its aggregates
    /// from reading back.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the read itself fails.
    pub(crate) async fn read_aggregation_pages(
        &self,
        scope: &TemporalReadScope<'_>,
        entity_ids: Vec<Identifier>,
        compiled: &CompiledTemporalQuery,
        names: &NameCompaction,
    ) -> Result<Vec<Result<EntityAggregationPage, UnreadEntity>>, TemporalError> {
        if entity_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut read = self
            .reader
            .query_entities_aggregation(scope, &entity_ids, compiled, GroupNaming::of(names, compiled))
            .await?;
        Ok(entity_ids
            .into_iter()
            .map(|entity_id| {
                let answer = read.remove(&entity_id);
                aggregation_page(entity_id, answer)
            })
            .collect())
    }
}

/// The page of `entity_id` the reader's `answer` for it holds: no period when
/// the compiled query aggregated nothing of it.
fn aggregation_page(entity_id: Identifier, answer: Option<Result<TemporalAggregationOutcome, TemporalError>>) -> Result<EntityAggregationPage, UnreadEntity> {
    match answer {
        None => Ok(EntityAggregationPage::read(entity_id, Vec::new(), None)),
        Some(Ok(outcome)) => Ok(EntityAggregationPage::read(entity_id, outcome.periods, outcome.origin)),
        Some(Err(error)) => Err(UnreadEntity {
            entity_id,
            error: Box::new(error),
        }),
    }
}

/// Cut every page of a response at the one period boundary any stream of any
/// of them was cut at, and report the whole-range period every stream of the
/// response shares, unless a Context Source answered a part of it; the cut, or
/// `None` when the response is complete.
///
/// A grid mixing months with days or time has no boundary a continuation could
/// lay its grid from, so its pages are never cut: they are served whole and
/// refused when they hold more periods than the budget.
///
/// # Errors
///
/// Returns [`TemporalError::TooManyResults`] when an unpaged page of mixed
/// periods exceeds the budget, or when a page of whole months has no period end
/// that lays its grid within the budget.
pub(crate) fn settle_aggregation_pages(compiled: &CompiledTemporalQuery, pages: &mut [EntityAggregationPage]) -> Result<Option<ResponseCut>, TemporalError> {
    let cut = common_period_cut(compiled, pages)?;
    settle_periods(compiled, pages, cut);
    Ok(cut)
}

/// The one period boundary every page of a response is cut at, as
/// [`settle_aggregation_pages`] cuts them.
///
/// # Errors
///
/// As for [`settle_aggregation_pages`].
pub(crate) fn common_period_cut(compiled: &CompiledTemporalQuery, pages: &[EntityAggregationPage]) -> Result<Option<ResponseCut>, TemporalError> {
    let period = compiled.representation.aggr_period_duration;
    if period.is_some_and(|period| period.grid() == PeriodGrid::Calendar && !period.is_whole_months()) {
        refuse_over_budget(compiled, pages)?;
        return Ok(None);
    }
    let cut = compiled
        .instances
        .page
        .direction()
        .and_then(|direction| PageCut::common(pages.iter().filter_map(|page| PageCut::of_periods(&page.rows, direction))));
    let cut = match (cut, period) {
        (Some(cut), Some(period)) if period.is_whole_months() => {
            let anchor = pages.iter().find_map(|page| page.origin);
            let moved = anchor.and_then(|anchor| cut.on_whole_month_grid(pages.iter().flat_map(|page| page.rows.iter()), anchor));
            Some(moved.ok_or_else(|| no_legal_end(compiled, pages))?)
        }
        (cut, _) => cut,
    };
    Ok(cut.map(|cut| ResponseCut::of_periods(cut, pages)))
}

/// Leave out of `pages` the periods past `cut`, the cut [`common_period_cut`] makes
/// of them, and report the whole-range period every stream of the response shares.
pub(crate) fn settle_periods(compiled: &CompiledTemporalQuery, pages: &mut [EntityAggregationPage], cut: Option<ResponseCut>) {
    if let Some(ResponseCut { cut, .. }) = cut {
        for page in pages.iter_mut() {
            page.rows.retain(|row| cut.keeps_period(row));
        }
    }
    if compiled.representation.aggr_period_duration.is_none() && compiled.contributed.source_answers() != SourceAnswers::Held {
        let range = WholeRange::of_response(pages.iter().flat_map(|page| page.rows.iter()));
        for row in pages.iter_mut().flat_map(|page| page.rows.iter_mut()) {
            range.close(row);
        }
    }
}

/// The periods one page may hold per attribute stream, when the request pages
/// its periods.
fn period_budget(compiled: &CompiledTemporalQuery) -> Option<u64> {
    match compiled.instances.page {
        InstancePage::Periods { budget } | InstancePage::PeriodsBackward { budget, .. } => Some(u64::from(budget.periods)),
        InstancePage::Whole | InstancePage::LastN { .. } | InstancePage::Forward { .. } | InstancePage::Backward { .. } => None,
    }
}

/// One attribute stream of one entity: the unit a period budget is counted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PeriodStream<'a> {
    /// The entity the stream belongs to.
    entity: &'a Identifier,
    /// The attribute the stream holds.
    attribute: &'a AttributeName,
    /// The `datasetId` of the stream's instances, absent for the default instance.
    dataset: Option<&'a Identifier>,
}

/// The most periods any one attribute stream of any entity holds in `pages`.
fn periods_per_stream(pages: &[EntityAggregationPage]) -> u64 {
    let mut periods: HashMap<PeriodStream<'_>, HashSet<DateTime<Utc>>> = HashMap::new();
    for page in pages {
        for row in &page.rows {
            let stream = PeriodStream {
                entity: &page.entity_id,
                attribute: &row.attribute_name,
                dataset: row.dataset_id.as_ref(),
            };
            periods.entry(stream).or_default().insert(row.period.start);
        }
    }
    periods
        .values()
        .map(HashSet::len)
        .max()
        .map_or(0, |count| u64::try_from(count).unwrap_or(u64::MAX))
}

/// Refuse an unpaged page of mixed periods that holds more periods than the
/// budget; a page that is not paged by periods is not checked.
fn refuse_over_budget(compiled: &CompiledTemporalQuery, pages: &[EntityAggregationPage]) -> Result<(), TemporalError> {
    let Some(maximum) = period_budget(compiled) else {
        return Ok(());
    };
    let held = periods_per_stream(pages);
    if held > maximum {
        return Err(TemporalError::too_many_results(held, maximum, ResultBound::AggregationPeriods));
    }
    Ok(())
}

/// The refusal of a page of whole months none of whose period ends lays the
/// grid within the budget. A continuation of the page needs at least one more
/// period than the budget holds, so the refusal counts one more than it.
fn no_legal_end(compiled: &CompiledTemporalQuery, pages: &[EntityAggregationPage]) -> TemporalError {
    let maximum = period_budget(compiled).unwrap_or_else(|| periods_per_stream(pages));
    TemporalError::too_many_results(maximum.saturating_add(1), maximum, ResultBound::AggregationPeriods)
}

/// The bounds a rendered aggregated page is held to.
#[derive(Clone, Copy)]
pub(crate) struct AggregationRendering<'r> {
    /// The query the page was read under.
    pub(crate) compiled: &'r CompiledTemporalQuery,
    /// The names the request context gives the attributes and types.
    pub(crate) names: &'r NameCompaction,
    /// The distinct groups one grouped aggregation may produce at most.
    pub(crate) max_groups: u64,
    /// The response's common cut.
    pub(crate) cut: Option<ResponseCut>,
}

/// Build one entity's aggregated representation at the response's common
/// cut.
///
/// # Errors
///
/// Returns [`TemporalError::TooManyResults`] when a grouped aggregation
/// produced more distinct groups than the broker's bound: one per row,
/// mirroring the delete-by-query bound. Returns the refusal of
/// [`name_entity_type`] for one grouped by the type of an entity of several.
pub(crate) fn render_aggregation_page(
    page: EntityAggregationPage,
    entity_types: &[EntityTypeName],
    rendering: AggregationRendering<'_>,
) -> Result<RenderedTemporalEntity, TemporalError> {
    let compiled = rendering.compiled;
    if compiled.representation.format.is_grouped() {
        let groups = page.rows.len() as u64;
        if groups > rendering.max_groups {
            return Err(TemporalError::too_many_results(groups, rendering.max_groups, ResultBound::AggregationGroups));
        }
    }
    let standing = page.standing();
    let time_range = period_time_range(&page.rows);
    let EntityAggregationPage { entity_id, mut rows, .. } = page;
    name_entity_type(&mut rows, entity_types, rendering.names)?;
    let rows = rows;
    let aggregates = aggregated_entity(
        entity_id,
        entity_types,
        &rows,
        &compiled.representation.aggr_methods,
        grouping_depth(compiled),
        rendering.names,
    );
    Ok(RenderedTemporalEntity {
        history: TemporalHistory::Aggregates(aggregates),
        standing,
        cut: rendering.cut,
        time_range,
        owed: None,
    })
}

#[cfg(test)]
mod tests {
    use crate::{
        error::TemporalError,
        read::aggregated_page::{EntityAggregationPage, settle_aggregation_pages},
        result_bound::ResultBound,
    };
    use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_type::AttributeType, temporal_format::TemporalFormat, time_prop::TimeProp};
    use andromeda_ngsi_ld_model::temporal::{
        StreamExtent,
        aggregation_row::TemporalAggregationRow,
        period_bounds::PeriodBounds,
        temporal_document::window_standing::WindowStanding,
    };
    use andromeda_ngsi_ld_query::{
        entity_selection::EntitySelection,
        temporal::{
            aggregation_period::AggregationPeriod,
            compiled::CompiledTemporalQuery,
            contributed_entities::ContributedEntities,
            instance_page::InstancePage,
            instance_selection::InstanceSelection,
            period_budget::PeriodBudget,
            representation::Representation,
            window::{TemporalWindow, TimeInterval},
        },
    };
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use chrono::{DateTime, Duration, Utc};
    use std::num::NonZeroU64;

    fn at(raw: &str) -> DateTime<Utc> {
        raw.parse().expect("a valid instant")
    }

    /// `totalCount` over `period` (none for the whole range) in `interval`,
    /// paged by 19 periods.
    fn aggregated(period: &str, interval: TimeInterval) -> CompiledTemporalQuery {
        let period = AggregationPeriod::of_parameter(period).expect("a valid period");
        let page = match period {
            Some(_) => InstancePage::Periods {
                budget: PeriodBudget {
                    periods: 19,
                    instances: NonZeroU64::new(1_000_000).expect("a positive budget"),
                },
            },
            None => InstancePage::Whole,
        };
        CompiledTemporalQuery::builder()
            .entities(EntitySelection::builder().build())
            .window(TemporalWindow::builder().timeproperty(TimeProp::Observed).interval(interval).build())
            .instances(InstanceSelection::builder().page(page).build())
            .representation(
                Representation::builder()
                    .format(TemporalFormat::AggregatedValues)
                    .aggr_methods(vec![AggrMethod::TotalCount])
                    .aggr_period_duration(period)
                    .sys_attrs(SysAttrsInclusion::Strip)
                    .build(),
            )
            .build()
    }

    /// One period of `speed` from `start` to `end`, in a stream read to
    /// `extent`.
    fn period(start: DateTime<Utc>, end: DateTime<Utc>, extent: StreamExtent) -> TemporalAggregationRow {
        TemporalAggregationRow {
            attribute_name: "https://example.com/speed".parse().expect("valid attribute name"),
            attribute_type: AttributeType::Property,
            dataset_id: None,
            period: PeriodBounds { start, end },
            avg: None,
            min: None,
            max: None,
            sum: None,
            sumsq: None,
            stddev: None,
            total_count: Some(1),
            distinct_count: None,
            group_keys: Vec::new(),
            stream_extent: extent,
        }
    }

    /// The hourly periods `from..to` hours after 2024-01-01, in a stream read
    /// to `extent`.
    fn hours(from: i64, to: i64, extent: StreamExtent) -> Vec<TemporalAggregationRow> {
        let origin = at("2024-01-01T00:00:00Z");
        (from..to)
            .map(|hour| period(origin + Duration::hours(hour), origin + Duration::hours(hour + 1), extent))
            .collect()
    }

    fn page(entity: &str, rows: Vec<TemporalAggregationRow>) -> EntityAggregationPage {
        EntityAggregationPage {
            entity_id: entity.parse().expect("a valid identifier"),
            standing: WindowStanding::Data,
            rows,
            origin: Some(at("2024-01-01T00:00:00Z")),
        }
    }

    /// The periods between consecutive `boundaries`, in a stream the page
    /// was cut in.
    fn between(boundaries: &[&str]) -> Vec<TemporalAggregationRow> {
        boundaries
            .windows(2)
            .map(|bounds| period(at(bounds[0]), at(bounds[1]), StreamExtent::Cut))
            .collect()
    }

    /// The `P1M` grid laid from 31 July 2020 up to 28 February 2021.
    const MONTHS_FROM_THE_31ST: [&str; 8] = [
        "2020-07-31T00:00:00Z",
        "2020-08-31T00:00:00Z",
        "2020-09-30T00:00:00Z",
        "2020-10-31T00:00:00Z",
        "2020-11-30T00:00:00Z",
        "2020-12-31T00:00:00Z",
        "2021-01-31T00:00:00Z",
        "2021-02-28T00:00:00Z",
    ];

    /// Clause 4.5.19.1: the range belongs to the response. Entities that are
    /// all of it share one. Beside those of a source each keeps its own, which
    /// the merge closes once it is known which of them the page holds.
    #[test]
    fn a_whole_range_is_closed_here_only_when_no_source_answered() {
        let start = at("2024-01-01T00:00:00Z");
        let ends = [at("2024-01-01T10:00:00Z"), at("2024-01-01T14:00:00Z")];
        let mut compiled = aggregated("PT0S", TimeInterval::After(start));
        for (contributed, closed) in [
            (ContributedEntities::default(), [ends[1]; 2]),
            (
                ContributedEntities::none_beside(["urn:ngsi-ld:Vehicle:3".parse().expect("a valid identifier")]),
                ends,
            ),
        ] {
            compiled.contributed = contributed;
            let mut pages = [("urn:ngsi-ld:Vehicle:1", ends[0]), ("urn:ngsi-ld:Vehicle:2", ends[1])]
                .map(|(vehicle, end)| page(vehicle, vec![period(start, end, StreamExtent::Whole)]));
            assert!(settle_aggregation_pages(&compiled, &mut pages).expect("settles").is_none());
            pretty_assertions::assert_eq!(pages.map(|page| page.rows[0].period.end), closed);
        }
    }

    /// A grid from the 31st of a month is a month-end grid, so every boundary
    /// is a month end and the page cut on 28 February lays the same grid again.
    #[test]
    fn a_month_page_cut_on_a_month_end_of_a_month_end_grid_continues_on_it() {
        let origin = at("2020-07-31T00:00:00Z");
        let compiled = aggregated("P1M", TimeInterval::After(origin));
        let mut pages = [EntityAggregationPage::read(
            "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier"),
            between(&MONTHS_FROM_THE_31ST),
            Some(origin),
        )];
        let cut = settle_aggregation_pages(&compiled, &mut pages).expect("settles").expect("the response was cut");
        pretty_assertions::assert_eq!(cut.cut.boundary, at("2021-02-28T00:00:00Z"));
        pretty_assertions::assert_eq!(pages[0].rows.len(), 7);
        let next = cut.range(TimeInterval::After(origin), None).next.expect("a continuation");
        pretty_assertions::assert_eq!(next.interval, TimeInterval::After(at("2021-02-28T00:00:00Z")));
    }

    /// A grid mixing months with days is served whole: its periods are never
    /// cut, and no continuation is offered.
    #[test]
    fn a_page_of_months_and_days_is_served_whole_and_never_cut() {
        let origin = at("2020-07-31T00:00:00Z");
        let compiled = aggregated("P1M1D", TimeInterval::After(origin));
        let rows = between(&["2020-07-31T00:00:00Z", "2020-09-01T00:00:00Z", "2020-10-01T00:00:00Z"]);
        let mut pages = [EntityAggregationPage::read(
            "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier"),
            rows,
            Some(origin),
        )];
        assert!(settle_aggregation_pages(&compiled, &mut pages).expect("settles").is_none());
        pretty_assertions::assert_eq!(pages[0].rows.len(), 2);
    }

    /// A mixed-duration page that holds more periods than the budget is refused
    /// with the aggregation periods bound.
    #[test]
    fn a_page_of_months_and_days_over_the_period_budget_is_refused() {
        let origin = at("2020-07-31T00:00:00Z");
        let mut compiled = aggregated("P1M1D", TimeInterval::After(origin));
        compiled.instances.page = InstancePage::Periods {
            budget: PeriodBudget {
                periods: 1,
                instances: NonZeroU64::new(1_000_000).expect("a positive budget"),
            },
        };
        let rows = between(&["2020-07-31T00:00:00Z", "2020-09-01T00:00:00Z", "2020-10-01T00:00:00Z"]);
        let mut pages = [EntityAggregationPage::read(
            "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier"),
            rows,
            Some(origin),
        )];
        let error = settle_aggregation_pages(&compiled, &mut pages).expect_err("over the budget");
        assert!(
            matches!(
                error,
                TemporalError::TooManyResults {
                    matched: 2,
                    maximum: 1,
                    bound: ResultBound::AggregationPeriods,
                }
            ),
            "{error:?}"
        );
    }

    /// An exact grid laid from any of its boundaries is the same grid, so its
    /// continuation opens on the boundary the page ends on.
    #[test]
    fn an_exact_page_continuation_opens_on_its_boundary() {
        let compiled = aggregated("PT1H", TimeInterval::After(at("2024-01-01T00:00:00Z")));
        let mut pages = [page("urn:ngsi-ld:Vehicle:1", hours(0, 19, StreamExtent::Cut))];
        let cut = settle_aggregation_pages(&compiled, &mut pages).expect("settles").expect("the response was cut");
        let next = cut.range(TimeInterval::After(at("2024-01-01T00:00:00Z")), None).next.expect("a continuation");
        pretty_assertions::assert_eq!(next.interval, TimeInterval::After(at("2024-01-01T19:00:00Z")));
    }

    /// Clause 6.3.10: one response, one `Content-Range`. Vehicle 1 was cut
    /// after 19 periods ending at 19:00; vehicle 2 holds 40 periods and was cut
    /// later, so both are cut at 19:00 and vehicle 2 keeps only the periods
    /// ending by then.
    #[test]
    fn every_entity_of_a_response_is_cut_at_the_earliest_period_boundary() {
        let compiled = aggregated("PT1H", TimeInterval::After(at("2024-01-01T00:00:00Z")));
        let mut pages = [
            page("urn:ngsi-ld:Vehicle:1", hours(0, 19, StreamExtent::Cut)),
            page("urn:ngsi-ld:Vehicle:2", hours(5, 24, StreamExtent::Cut)),
        ];
        let cut = settle_aggregation_pages(&compiled, &mut pages)
            .expect("settles")
            .expect("the response was cut")
            .cut;
        pretty_assertions::assert_eq!(cut.boundary, at("2024-01-01T19:00:00Z"));
        pretty_assertions::assert_eq!(pages[0].rows.len(), 19);
        pretty_assertions::assert_eq!(pages[1].rows.len(), 14);
        assert!(pages.iter().flat_map(|page| &page.rows).all(|row| row.period.end <= cut.boundary));
    }

    /// A response no stream of which was cut keeps every period.
    #[test]
    fn a_response_no_stream_was_cut_in_is_complete() {
        let compiled = aggregated("PT1H", TimeInterval::After(at("2024-01-01T00:00:00Z")));
        let mut pages = [page("urn:ngsi-ld:Vehicle:1", hours(0, 40, StreamExtent::Whole))];
        assert!(settle_aggregation_pages(&compiled, &mut pages).expect("settles").is_none());
        pretty_assertions::assert_eq!(pages[0].rows.len(), 40);
    }

    /// Clause 4.5.19.1: the whole-range period of `after` ends at the most
    /// recent instant any stream of the response holds, for every entity.
    #[test]
    fn the_whole_range_period_of_a_response_is_one_range_for_every_entity() {
        let compiled = aggregated("PT0S", TimeInterval::After(at("2024-01-01T00:00:00Z")));
        let start = at("2024-01-01T00:00:00Z");
        let mut pages = [
            page("urn:ngsi-ld:Vehicle:1", vec![period(start, at("2024-01-02T15:00:00Z"), StreamExtent::Whole)]),
            page("urn:ngsi-ld:Vehicle:2", vec![period(start, at("2024-01-01T09:00:00Z"), StreamExtent::Whole)]),
        ];
        assert!(settle_aggregation_pages(&compiled, &mut pages).expect("settles").is_none());
        for row in pages.iter().flat_map(|page| &page.rows) {
            pretty_assertions::assert_eq!(row.period.start, start);
            pretty_assertions::assert_eq!(row.period.end, at("2024-01-02T15:00:00Z"));
        }
    }
}
