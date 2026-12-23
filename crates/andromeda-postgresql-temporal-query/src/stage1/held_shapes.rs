//! Which disqualifying combinations of attribute, family and value shape the
//! instances an aggregated temporal representation aggregates carry.
//!
//! Clause 5.7.4.4 refuses an aggregated representation when a requested
//! Attribute of the selected Entities is not eligible for a requested method,
//! and the representation aggregates only the instances inside the temporal
//! window on its axis, of an Attribute that `q` or the geo-query names those
//! meeting them, of the datasets `datasetId` names (step S8), and under a
//! `lastN` the last n of each stream. The statement looks for each combination
//! among exactly those instances, through the predicate and the `lastN` read
//! the aggregation statement reads them with, and stops at the first instance
//! carrying it.
//!
//! A query looks among the Entities stage 1 selects, unpaginated, so a page
//! never answers what another page of the same request refuses. It looks past
//! the Entities a Context Source contributed to a split query, which the
//! filters select and narrow once their parts are merged, and under a `lastN`
//! past every Entity a source answered a part of: the last n instances of such
//! an Entity are those of its parts together. The aggregation over the merged
//! parts judges the ones looked past. The selection
//! is narrowed to the candidates first: the Evolutions holding a recorded
//! stream of one of the combinations in a requested dataset, reached through
//! the distinct shape masks holding it, and, where the branch reads its
//! queue, every Entity a queued intent names, whose entries no catalogue row
//! holds yet. The work therefore follows the streams carrying a refusing
//! shape, not the size of the selection.

use crate::{
    aggregated_page::every_column,
    alias::{Ah, Rs},
    history::represented_instances,
    recorded_shape::recorded_shape,
    shape_mask::holds_combination,
    shape_mask_walk::{HeldMasks, held_masks},
    stage1::{
        entity_conditions::{PatternTest, build_entity_conditions_for_temporal},
        evolution_walk::{Among, evolution_rows},
        queued_candidates::{queued_candidates, stream_holder},
        window_match::window_match,
    },
    stream_page::latest_instances,
    stream_parts::St,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{dataset_selector::DatasetFilter, temporal::compiled::CompiledTemporalQuery};
use andromeda_postgresql_query::{
    dataset_predicate::dataset_condition,
    error::RenderError,
    geo_reference::ReferenceReading,
    history_source::{
        BesideComparison,
        EvolutionColumns,
        HistoryBranch,
        HistoryOf,
        PendingEntries,
        attribute_rows::{attribute_rows, stream_rows},
    },
    one_time_gate::candidates::Candidates,
    query_names::QueryNames,
};
use andromeda_postgresql_schema::{
    current::{E, Entities},
    temporal::{AttributeHistory, TemporalAttributeStreams},
};
use andromeda_postgresql_seaquery::{branch::qualified, literal::int_literal, pg_array::is_none_of, statement_planning::StatementPlanning};
use andromeda_postgresql_stored_form::{history_grain::HistoryGrain, tombstone::carries_a_value};
use andromeda_postgresql_stored_values::{attribute_kind::AttributeKind, attribute_name_key::AttributeNameKey, recorded_shape::RecordedShape};
use sea_query::{Condition, Expr, ExprTrait, Iden, JoinType, Query, SelectStatement, SimpleExpr, UnionType, WithClause};
use std::num::NonZeroU32;

/// The name the statement projects the position of a carried combination
/// under.
#[derive(Iden, Clone, Copy)]
#[iden = "combination"]
pub struct CombinationColumn;

/// One combination of attribute, family and value shape the statement looks
/// for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapeCombination {
    /// The attribute, by its dictionary key.
    pub attribute: AttributeNameKey,
    /// The family an instance was written as.
    pub kind: AttributeKind,
    /// The refined shape its value was recorded in.
    pub shape: RecordedShape,
}

/// How PostgreSQL may plan the statement [`build_held_shapes_query`] builds.
///
/// The candidates a combination names range from none to most of the branch,
/// so the plan is chosen for the combinations bound.
pub const HELD_SHAPES_PLANNING: StatementPlanning = StatementPlanning::BoundValues;

/// The Entities whose instances the statement looks among.
#[derive(Debug, Clone, Copy)]
pub enum ShapeHolders<'a> {
    /// The one Entity a retrieval names (clause 5.7.3).
    Entity(&'a Identifier),
    /// Every Entity stage 1 selects.
    Selected,
}

/// The statement answering, under [`CombinationColumn`], the position in
/// `combinations` of each one an instance the representation `compiled`
/// aggregates carries, for the Entities `holders` names, read with the names
/// the query resolved; `None` when there is nothing to look for.
///
/// # Errors
///
/// Fails as rendering the entity conditions of stage 1 fails.
pub fn build_held_shapes_query(
    branch: &HistoryBranch,
    holders: ShapeHolders<'_>,
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    combinations: &[ShapeCombination],
) -> Result<Option<SelectStatement>, RenderError> {
    let reading = ReferenceReading::under(HELD_SHAPES_PLANNING);
    let mut branches = Vec::with_capacity(combinations.len());
    for (position, combination) in (0_i64..).zip(combinations.iter().copied()) {
        let carried = match holders {
            ShapeHolders::Entity(entity_id) => {
                carrying_instance(branch, &HistoryOf::Entity(Expr::val(entity_id.as_str())), compiled, names, combination, reading)?
            }
            ShapeHolders::Selected => selected_holder(branch, compiled, names, combination, reading)?,
        };
        let mut held = Query::select();
        held.expr_as(int_literal(position), CombinationColumn).and_where(Expr::exists(carried));
        branches.push(held.take());
    }
    let mut branches = branches.into_iter();
    let Some(mut statement) = branches.next() else {
        return Ok(None);
    };
    for held in branches {
        statement.union(UnionType::All, held);
    }
    match holders {
        ShapeHolders::Entity(_) => {}
        ShapeHolders::Selected => {
            statement.with_cte(
                WithClause::new()
                    .cte(Candidates::FIRST.stored(candidates(branch, compiled, combinations)))
                    .to_owned(),
            );
        }
    }
    Ok(Some(statement))
}

/// `SELECT 1` from an Evolution stage 1 selects among the candidates whose
/// instances `combination` is carried by.
///
/// The Evolutions are those the count of stage 1 reads, narrowed to the
/// candidates, under every filter and the step S1 window match where the
/// filters do not already require it, and none is paged.
fn selected_holder(
    branch: &HistoryBranch,
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    combination: ShapeCombination,
    reading: ReferenceReading,
) -> Result<SelectStatement, RenderError> {
    let narrowed = evolution_rows(branch, compiled, names, Among::Candidates);
    let conditions = build_entity_conditions_for_temporal(branch, compiled, names, narrowed.type_test, PatternTest::Tested, reading)?;
    let evolution = HistoryOf::Evolution(EvolutionColumns {
        id: Expr::col((E, Entities::Id)),
        key: Expr::col((E, Entities::EntityKey)),
    });
    let mut holder = Query::select();
    holder
        .expr(int_literal(1))
        .from(narrowed.counted)
        .cond_where(conditions)
        .and_where_option(window_match(branch, compiled, names, BesideComparison::Key))
        .and_where_option(judged_here(compiled))
        .and_where(Expr::exists(carrying_instance(branch, &evolution, compiled, names, combination, reading)?));
    Ok(holder.take())
}

/// Whether the instances of the selected Evolution held here decide which of
/// them the representation aggregates; `None` when those of every one do.
///
/// Clause 5.7.4.4 applies the filters of a split query to the merged Entity,
/// so the ones a contributed Entity meets are not known here, and `lastN`
/// counts the merged instances of every Entity a source holds a part of.
fn judged_here(compiled: &CompiledTemporalQuery) -> Option<SimpleExpr> {
    let judged_merged = match compiled.instances.page.requested_last_n() {
        Some(_) => compiled.contributed.answered(),
        None => compiled.contributed.as_slice(),
    };
    (!judged_merged.is_empty()).then(|| is_none_of(Expr::col((E, Entities::Id)), judged_merged.iter().map(ToString::to_string)))
}

/// `SELECT 1` from an instance of the Evolution `of` names that the
/// representation `compiled` aggregates and that carries `combination`.
///
/// Tombstones carry no value and so no shape.
fn carrying_instance(
    branch: &HistoryBranch,
    of: &HistoryOf,
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    combination: ShapeCombination,
    reading: ReferenceReading,
) -> Result<SelectStatement, RenderError> {
    let aggregated = represented_instances(branch, of, compiled, names, reading)?.add(carries_a_value(Ah));
    let mut instance = match compiled.instances.page.requested_last_n() {
        Some(n) => among_latest(branch, of, compiled, &aggregated, combination.attribute, n),
        None => among_every(branch, of, aggregated, combination.attribute),
    };
    instance
        .expr(int_literal(1))
        .and_where(Expr::col((Ah, AttributeHistory::AttributeKind)).eq(combination.kind.code()))
        .and_where(recorded_shape().eq(combination.shape.code()));
    Ok(instance.take())
}

/// Every instance `aggregated` admits of the `attribute` the Evolution `of`
/// names holds, projecting nothing yet.
fn among_every(branch: &HistoryBranch, of: &HistoryOf, aggregated: Condition, attribute: AttributeNameKey) -> SelectStatement {
    let mut every = Query::select();
    every
        .from(attribute_rows(branch, of, Ah))
        .cond_where(aggregated)
        .and_where(Expr::col((Ah, HistoryGrain::AttributeNameKey)).eq(attribute.get()));
    every
}

/// The last `n` of the instances `aggregated` admits of every stream of
/// `attribute` the Evolution `of` names holds, projecting nothing yet: under a
/// `lastN` the representation aggregates those alone (clauses 5.7.3.4 and
/// 5.7.4.4), every page of it together.
///
/// The read ends in `OFFSET 0`, so PostgreSQL keeps an `EXISTS` over it a
/// subplan run for one Evolution at a time. Turned into a semi-join, it could
/// read the last instances of every stream of the branch before it drops those
/// of the Evolutions not selected.
fn among_latest(
    branch: &HistoryBranch,
    of: &HistoryOf,
    compiled: &CompiledTemporalQuery,
    aggregated: &Condition,
    attribute: AttributeNameKey,
    n: NonZeroU32,
) -> SelectStatement {
    // A stream read on its own takes its Evolution's identifier from the
    // stream row, which a row named by surrogate key does not carry.
    let of = match of {
        // clone: the identifier stays with the caller's read
        HistoryOf::Evolution(EvolutionColumns { id, .. }) => &HistoryOf::Entity(id.clone()),
        HistoryOf::Entity(_) | HistoryOf::EveryEntity => of,
    };
    let mut latest = Query::select();
    latest
        .from(stream_rows(branch, of, St))
        .join_lateral(
            JoinType::Join,
            latest_instances(branch, compiled, aggregated, n, every_column),
            Ah,
            SimpleExpr::from(true),
        )
        .and_where(Expr::col((St, HistoryGrain::AttributeNameKey)).eq(attribute.get()))
        .offset(0);
    latest
}

/// The Evolutions holding a recorded stream of one of `combinations` in a
/// dataset `compiled` names: their surrogate keys over recorded rows alone;
/// where the branch reads its queue, their identifiers beside every queued
/// Entity, whose queued entries no catalogue row holds.
///
/// The streams are reached through the distinct masks of the combinations'
/// attributes that hold one of them, one index range each, so a combination
/// no stream holds costs the walk of its attribute's masks alone.
fn candidates(branch: &HistoryBranch, compiled: &CompiledTemporalQuery, combinations: &[ShapeCombination]) -> SelectStatement {
    let held = |column: TemporalAttributeStreams| Expr::col((HeldMasks, column));
    let carried = combinations.iter().fold(Condition::any(), |carried, combination| {
        carried.add(
            Condition::all()
                .add(held(TemporalAttributeStreams::AttributeNameKey).eq(combination.attribute.get()))
                .add(holds_combination(
                    held(TemporalAttributeStreams::ShapeMask),
                    combination.kind,
                    combination.shape,
                )),
        )
    });
    let mut attributes: Vec<i32> = combinations.iter().map(|combination| combination.attribute.get()).collect();
    attributes.sort_unstable();
    attributes.dedup();
    let attributes = attributes;
    let mut candidates = Query::select();
    candidates
        .from(HeldMasks)
        .join_as(
            JoinType::Join,
            qualified(branch.schema(), TemporalAttributeStreams::Table),
            Rs,
            Expr::col((Rs, TemporalAttributeStreams::AttributeNameKey))
                .equals((HeldMasks, TemporalAttributeStreams::AttributeNameKey))
                .and(Expr::col((Rs, TemporalAttributeStreams::ShapeMask)).equals((HeldMasks, TemporalAttributeStreams::ShapeMask))),
        )
        .cond_where(carried)
        .cond_where(dataset_condition(
            &Expr::col((Rs, TemporalAttributeStreams::DatasetKey)),
            &DatasetFilter::from_selectors(&compiled.instances.dataset_id_filter),
        ))
        .with_cte(held_masks(branch, &attributes, None));
    stream_holder(&mut candidates, branch, None);
    match branch.pending() {
        PendingEntries::Absent => {}
        PendingEntries::Unioned => {
            candidates.union(UnionType::All, queued_candidates(branch));
        }
    }
    candidates
}

#[cfg(test)]
mod tests {
    use crate::stage1::{
        held_shapes::{ShapeCombination, ShapeHolders, build_held_shapes_query},
        query_fixture::{instant, minimal_compiled, typed, vehicle_is_known, vehicle_selector},
    };
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::{
        dataset_selector::DatasetSelector,
        filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
        temporal::{
            compiled::CompiledTemporalQuery,
            contributed_entities::{ContributedEntities, ContributedRendering},
            instance_page::InstancePage,
            period_budget::PeriodBudget,
            window::TimeInterval,
        },
    };
    use andromeda_postgresql_query::{history_source::HistoryBranch, query_names::QueryNames};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{
        attribute_kind::AttributeKind,
        attribute_name_key::AttributeNameKey,
        recorded_shape::RecordedShape,
        resolved_names::ResolvedNames,
    };
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, IntoIden, PostgresQueryBuilder, SelectStatement};
    use std::num::{NonZeroU32, NonZeroU64};

    /// A `lastN` of two.
    const LAST_TWO: NonZeroU32 = NonZeroU32::MIN.saturating_add(1);

    /// A `String` recorded as a `Property` under the attribute keyed 7.
    fn string_load() -> ShapeCombination {
        ShapeCombination {
            attribute: AttributeNameKey::from(7),
            kind: AttributeKind::Property,
            shape: RecordedShape::String,
        }
    }

    fn truck() -> Identifier {
        "urn:ngsi-ld:Truck:1".parse().expect("valid URI")
    }

    /// A query with every filter absent but a window after 2024 on `axis`.
    fn after_2024(axis: TimeProp) -> CompiledTemporalQuery {
        let mut compiled = minimal_compiled();
        compiled.window.timeproperty = axis;
        compiled.window.interval = TimeInterval::After(instant("2024-01-01T00:00:00Z"));
        compiled
    }

    fn rendered(
        branch: &HistoryBranch,
        holders: ShapeHolders<'_>,
        names: &QueryNames,
        compiled: &CompiledTemporalQuery,
        combinations: &[ShapeCombination],
    ) -> SelectStatement {
        build_held_shapes_query(branch, holders, compiled, names, combinations)
            .expect("renderable")
            .expect("a combination to look for")
    }

    #[test]
    fn nothing_to_look_for_builds_no_statement() {
        let built = build_held_shapes_query(
            &HistoryBranch::live_recorded(),
            ShapeHolders::Entity(&truck()),
            &minimal_compiled(),
            &QueryNames::default(),
            &[],
        )
        .expect("renderable");
        assert!(built.is_none());
    }

    /// Clause 5.7.3: a retrieval aggregates the instances of the one Entity it
    /// names inside the window, so no catalogue of any other Entity is read.
    #[test]
    fn a_retrieval_looks_among_the_instances_of_its_entity_inside_the_window() {
        let statement = rendered(
            &HistoryBranch::live_recorded(),
            ShapeHolders::Entity(&truck()),
            &QueryNames::default(),
            &after_2024(TimeProp::Observed),
            &[string_load()],
        );
        assert_statement_snapshot!("held-shapes-a-retrieval-looks-among-the-instances-of-its-entity-inside-the-window", statement);
    }

    /// Clause 5.2.21 places an instance on the axis the request names, so the
    /// window is read on that axis alone.
    #[test]
    fn the_window_is_read_on_the_requested_axis() {
        let statement = rendered(
            &HistoryBranch::live_recorded(),
            ShapeHolders::Entity(&truck()),
            &QueryNames::default(),
            &after_2024(TimeProp::Modified),
            &[string_load()],
        );
        assert_statement_snapshot!("held-shapes-the-window-is-read-on-the-requested-axis", statement);
    }

    #[test]
    fn each_combination_answers_its_own_position() {
        let array = ShapeCombination {
            shape: RecordedShape::Array,
            ..string_load()
        };
        let statement = rendered(
            &HistoryBranch::live_recorded(),
            ShapeHolders::Entity(&truck()),
            &QueryNames::default(),
            &after_2024(TimeProp::Observed),
            &[string_load(), array],
        );
        assert_statement_snapshot!("held-shapes-each-combination-answers-its-own-position", statement);
    }

    /// Clause 5.7.4.4 judges the Entities the query selects: the selection is
    /// read narrowed to the Evolutions holding a stream of the combination,
    /// under every filter stage 1 applies, and unpaginated.
    #[test]
    fn a_query_looks_among_the_selected_holders_of_the_combination() {
        let statement = rendered(
            &HistoryBranch::live_recorded(),
            ShapeHolders::Selected,
            &vehicle_is_known(),
            &{
                let mut compiled = typed(vec![vehicle_selector()]);
                compiled.window.interval = TimeInterval::After(instant("2024-01-01T00:00:00Z"));
                compiled
            },
            &[string_load()],
        );
        assert_statement_snapshot!("held-shapes-a-query-looks-among-the-selected-holders-of-the-combination", statement);
    }

    /// Clause 5.7.4.4 step S8: the instances of the datasets `datasetId` names
    /// are the ones aggregated, so both the candidates and the instances are
    /// read in those datasets.
    #[test]
    fn the_dataset_parameter_narrows_the_candidates_and_the_instances() {
        let mut compiled = after_2024(TimeProp::Observed);
        compiled.instances.dataset_id_filter = vec!["urn:ngsi-ld:Dataset:one".parse::<DatasetSelector>().expect("a valid dataset selector")];
        let statement = rendered(
            &HistoryBranch::live_recorded(),
            ShapeHolders::Selected,
            &QueryNames::default(),
            &compiled,
            &[string_load()],
        );
        assert_statement_snapshot!("held-shapes-the-dataset-parameter-narrows-the-candidates-and-the-instances", statement);
    }

    /// No catalogue row holds a queued entry yet, so every Entity a queued
    /// intent names is a candidate, and its instances are read with the queued
    /// entries the application would write.
    #[test]
    fn a_queued_branch_adds_every_queued_entity_to_the_candidates() {
        let statement = rendered(
            &HistoryBranch::live(),
            ShapeHolders::Selected,
            &QueryNames::default(),
            &after_2024(TimeProp::Observed),
            &[string_load()],
        );
        assert_statement_snapshot!("held-shapes-a-queued-branch-adds-every-queued-entity-to-the-candidates", statement);
    }

    /// The attribute the `q` of [`heavy_loads`] names, keyed 7.
    const LOAD: &str = "https://example.com/load";

    /// The names resolved with [`LOAD`] keyed 7.
    fn load_is_known() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs([(LOAD.parse().expect("valid attribute name"), AttributeNameKey::from(7))]),
            ..QueryNames::default()
        }
    }

    /// A query after 2024 whose `q` keeps the heavy loads.
    fn heavy_loads() -> CompiledTemporalQuery {
        let mut compiled = after_2024(TimeProp::Observed);
        compiled.entities.q = Some(CompiledFilter::new(
            EXAMPLE_NAMESPACE
                .expanded(format!("\"{LOAD}\"==\"heavy\"").parse::<Filter<Written>>().expect("q parses"))
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        ));
        compiled
    }

    /// Clause 5.7.4.4 aggregates the instances that meet `q`, so a query whose
    /// `q` names the attribute looks among those.
    #[test]
    fn a_query_with_a_q_looks_among_the_instances_meeting_it() {
        let statement = rendered(
            &HistoryBranch::live_recorded(),
            ShapeHolders::Selected,
            &load_is_known(),
            &heavy_loads(),
            &[string_load()],
        );
        let text = statement.to_string(PostgresQueryBuilder);
        assert!(!text.contains("\"ah\".\"entity_id\""), "{text}");
        assert_statement_snapshot!("held-shapes-a-query-with-a-q-looks-among-the-instances-meeting-it", statement);
    }

    /// Clause 5.7.4.4 applies the filters of a split query once the parts are
    /// merged, so an Entity a Context Source contributed to may not be
    /// selected at all, or be left the instances this broker holds no trace
    /// of. It is judged over its merged instances.
    #[test]
    fn a_split_query_looks_past_the_entities_a_source_contributed_to() {
        let mut compiled = heavy_loads();
        compiled.contributed = ContributedEntities::new([truck()], ContributedRendering::Merged);
        let statement = rendered(
            &HistoryBranch::live_recorded(),
            ShapeHolders::Selected,
            &load_is_known(),
            &compiled,
            &[string_load()],
        );
        assert_statement_snapshot!("held-shapes-a-split-query-looks-past-the-entities-a-source-contributed-to", statement);
    }

    /// Clauses 5.7.3.4 and 5.7.4.4 aggregate "only the Attribute instances (up
    /// to lastN)", so an instance older than the last n of its stream refuses
    /// nothing: a retrieval looks among the last n of each stream of its Entity.
    #[test]
    fn a_retrieval_with_a_last_n_looks_among_the_last_instances_of_each_stream() {
        let mut compiled = after_2024(TimeProp::Observed);
        compiled.instances.page = InstancePage::LastN { n: LAST_TWO };
        let statement = rendered(
            &HistoryBranch::live_recorded(),
            ShapeHolders::Entity(&truck()),
            &QueryNames::default(),
            &compiled,
            &[string_load()],
        );
        assert_statement_snapshot!("held-shapes-a-retrieval-with-a-last-n-looks-among-the-last-instances-of-each-stream", statement);
    }

    /// A `lastN` above the broker's maximum is paged backwards, and a page
    /// refuses what any page of it would: the instances looked among are the
    /// last n asked for, never those of one page.
    #[test]
    fn a_paged_last_n_is_judged_over_every_page_of_it() {
        let judged = |page: InstancePage| {
            let mut compiled = after_2024(TimeProp::Observed);
            compiled.instances.page = page;
            rendered(
                &HistoryBranch::live(),
                ShapeHolders::Selected,
                &QueryNames::default(),
                &compiled,
                &[string_load()],
            )
            .to_string(PostgresQueryBuilder)
        };
        let paged = InstancePage::PeriodsBackward {
            budget: PeriodBudget {
                periods: 1,
                instances: NonZeroU64::MIN,
            },
            requested: LAST_TWO,
        };
        assert_eq!(judged(paged), judged(InstancePage::LastN { n: LAST_TWO }));
    }

    #[test]
    fn a_query_with_a_last_n_looks_among_the_last_instances_of_the_selected_holders() {
        let mut compiled = after_2024(TimeProp::Observed);
        compiled.instances.page = InstancePage::LastN { n: LAST_TWO };
        let statement = rendered(
            &HistoryBranch::live_recorded(),
            ShapeHolders::Selected,
            &QueryNames::default(),
            &compiled,
            &[string_load()],
        );
        assert_statement_snapshot!(
            "held-shapes-a-query-with-a-last-n-looks-among-the-last-instances-of-the-selected-holders",
            statement
        );
    }

    /// Clause 5.7.4.4 takes the last n instances of the merged Entity, so an
    /// Entity a source answered a part of is left to the aggregation of its
    /// parts; without a `lastN` every instance held here is one of them.
    #[test]
    fn a_query_with_a_last_n_leaves_an_entity_a_source_answered_to_the_merge() {
        let judged = |page: InstancePage| {
            let mut compiled = after_2024(TimeProp::Observed);
            compiled.instances.page = page;
            compiled.contributed = ContributedEntities::none_beside([truck()]);
            rendered(
                &HistoryBranch::live_recorded(),
                ShapeHolders::Selected,
                &QueryNames::default(),
                &compiled,
                &[string_load()],
            )
            .to_string(PostgresQueryBuilder)
        };
        let leaves_out = r#""e"."id" <> 'urn:ngsi-ld:Truck:1'"#;
        let last = judged(InstancePage::LastN { n: LAST_TWO });
        assert!(last.contains(leaves_out), "{last}");
        let whole = judged(InstancePage::Whole);
        assert!(!whole.contains(leaves_out), "{whole}");
    }

    #[test]
    fn a_snapshot_branch_reads_its_own_catalogue() {
        let snapshot = HistoryBranch::recorded_in(Alias::new("snap_1").into_iden());
        let statement = rendered(
            &snapshot,
            ShapeHolders::Selected,
            &QueryNames::default(),
            &after_2024(TimeProp::Observed),
            &[string_load()],
        );
        assert_statement_snapshot!("held-shapes-a-snapshot-branch-reads-its-own-catalogue", statement);
    }
}
