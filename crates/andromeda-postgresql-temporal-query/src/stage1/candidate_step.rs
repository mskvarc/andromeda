//! The candidate step a stage 1 statement takes: one bounded index read that
//! names the few Evolutions a filter can keep, so the page and the count are
//! cut from the walk narrowed to them rather than from every Evolution the
//! walk yields.
//!
//! A statement takes one step at most. Every filter the step does not answer
//! is tested on the narrowed walk, and a request no step applies to walks as
//! before. A `q` term gets no step of its own: history holds no index of its
//! values that a numeric write could afford to keep.

use crate::stage1::{
    WALK_PLANNING,
    bucket_candidates::{BUCKET_CANDIDATE_BOUND, BUCKET_ROWS, BUCKET_SHORT_WALK, BucketRead},
    entity_conditions::PatternTest,
    extent_candidates::{EXTENT_CANDIDATE_BOUND, EXTENT_SHORT_WALK, ExtentRead},
    pattern_candidates::pattern_candidates,
    scope_candidates::{SCOPE_CANDIDATE_BOUND, SCOPE_SHORT_WALK, scope_candidates},
    window_candidates::{WINDOW_CANDIDATE_BOUND, WINDOW_DENSE_WALK, WINDOW_SHORT_WALK, WindowRead},
};
use andromeda_ngsi_ld_query::{
    entity_selection::ConsideredEntities,
    pattern::Pattern,
    scope::scope_query::ScopeQuery,
    temporal::{compiled::CompiledTemporalQuery, contributed_entities::ContributedEntities},
};
use andromeda_postgresql_query::{
    error::RenderError,
    geo_reference::ReferenceReading,
    history_source::HistoryBranch,
    id_pattern_trigrams::{ID_PATTERN_CANDIDATE_BOUND, ID_PATTERN_SHORT_WALK, trigram_pattern},
    one_time_gate::{
        COUNT_CANDIDATE_BOUND,
        bounded,
        candidates::{CandidateRows, Candidates},
    },
    query_names::QueryNames,
};
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use sea_query::{CommonTableExpression, SimpleExpr};

/// The candidate step a stage 1 statement takes.
#[derive(Debug, Clone)]
pub(super) enum CandidateStep<'q> {
    /// The lone selector's `idPattern` (clause 5.7.2), when it leaves the
    /// identifier's start open: the catalogue's trigram index yields the
    /// identifiers it matches, each rechecked against it.
    IdPattern(&'q Pattern),
    /// The `scopeQ` (clause 4.19): the Scope path index yields the Evolutions
    /// with a recorded Scope matching one of its paths, beside the Entities a
    /// Context Source contributed to a split query, which the Scope query
    /// does not decide locally.
    ScopePaths(&'q ScopeQuery, &'q ContributedEntities),
    /// The geoquery (clause 4.10), when its relation admits a box and its
    /// window is on `observedAt` and opens or closes at an instant: the
    /// stream bucket index yields the Evolutions of the selected types holding
    /// a stream of the `GeoProperty` with a bucket in the window whose box
    /// meets it, beside the contributed Entities. Its read bounds the bucket
    /// rows as well as the Evolutions they name.
    GeometryBuckets(BucketRead<'q>),
    /// The geoquery (clause 4.10), when its relation admits a box and its
    /// window is one the buckets do not summarise: the stream extent index
    /// yields the Evolutions holding a stream of the `GeoProperty` whose
    /// extent meets it, beside the contributed Entities.
    GeometryExtents(ExtentRead<'q>),
    /// The window (clause 4.11) when it opens at an instant: the horizon
    /// index yields the Evolutions whose instances may reach the window.
    Window(WindowRead),
}

/// How the count of a stage 1 statement with a candidate step is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CountRead {
    /// From the walk narrowed to the candidates while they number at most the
    /// bound, else from the walk.
    Gated(u64),
    /// From the walk, whose window match already finds the Evolutions a
    /// window answers by a semi-join over the time indexes.
    Walked,
}

impl CountRead {
    /// How PostgreSQL may plan the count.
    pub(super) const fn planning(self) -> StatementPlanning {
        match self {
            // The count's arm is chosen by a bound only its values decide.
            CountRead::Gated(_) => StatementPlanning::BoundValues,
            CountRead::Walked => WALK_PLANNING,
        }
    }
}

impl<'q> CandidateStep<'q> {
    /// The step stage 1 takes for `compiled`, `None` when the walk answers
    /// alone.
    ///
    /// The cheapest bounded read that applies is taken: the identifier
    /// pattern, then the Scope paths, then the geometry buckets, then the
    /// geometry extents, then the window. A requested ordering cuts the page
    /// in an order no candidates are read in, so it keeps the walk. The
    /// identifier pattern applies when one selector carries it: several
    /// selectors pair each pattern with its own type, which one read of the
    /// trigrams cannot.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::ReferenceGeometryEncoding`] when the geoquery's
    /// reference geometry has no EWKB spelling the store can bind.
    pub(super) fn chosen(compiled: &'q CompiledTemporalQuery, names: &'q QueryNames) -> Result<Option<CandidateStep<'q>>, RenderError> {
        match compiled.entities.considered {
            ConsideredEntities::Selected => {}
            ConsideredEntities::NoEntity => return Ok(None),
        }
        if compiled.ordering.is_some() {
            return Ok(None);
        }
        let pattern = match compiled.entities.selectors.as_slice() {
            [selector] => trigram_pattern(selector.identifier_axis()),
            _ => None,
        };
        if let Some(pattern) = pattern {
            return Ok(Some(CandidateStep::IdPattern(pattern)));
        }
        if let Some(scope_q) = compiled.entities.scope_q.as_ref() {
            return Ok(Some(CandidateStep::ScopePaths(scope_q, &compiled.contributed)));
        }
        if let Some(buckets) = BucketRead::of(compiled, names)? {
            return Ok(Some(CandidateStep::GeometryBuckets(buckets)));
        }
        if let Some(extents) = ExtentRead::of(compiled, names)? {
            return Ok(Some(CandidateStep::GeometryExtents(extents)));
        }
        Ok(WindowRead::of(compiled).map(CandidateStep::Window))
    }

    /// How many Evolutions the short walk visits before the candidates are
    /// read.
    pub(super) const fn short_walk(&self) -> u32 {
        match self {
            CandidateStep::IdPattern(_) => ID_PATTERN_SHORT_WALK,
            CandidateStep::ScopePaths(..) => SCOPE_SHORT_WALK,
            CandidateStep::GeometryBuckets(_) => BUCKET_SHORT_WALK,
            CandidateStep::GeometryExtents(_) => EXTENT_SHORT_WALK,
            CandidateStep::Window(_) => WINDOW_SHORT_WALK,
        }
    }

    /// The most candidates a page reads before it walks instead.
    pub(super) const fn bound(&self) -> u64 {
        match self {
            CandidateStep::IdPattern(_) => ID_PATTERN_CANDIDATE_BOUND,
            CandidateStep::ScopePaths(..) => SCOPE_CANDIDATE_BOUND,
            CandidateStep::GeometryBuckets(_) => BUCKET_CANDIDATE_BOUND,
            CandidateStep::GeometryExtents(_) => EXTENT_CANDIDATE_BOUND,
            CandidateStep::Window(_) => WINDOW_CANDIDATE_BOUND,
        }
    }

    /// The index rows the step's read takes before it names its candidates,
    /// bounded on their own; `None` for a read whose index yields each
    /// candidate once.
    const fn rows(&self) -> Option<CandidateRows> {
        match self {
            CandidateStep::GeometryBuckets(_) => Some(BUCKET_ROWS),
            CandidateStep::IdPattern(_) | CandidateStep::ScopePaths(..) | CandidateStep::GeometryExtents(_) | CandidateStep::Window(_) => None,
        }
    }

    /// The gate of the branch cut from the candidates of a statement bounded
    /// at `bound`: the rows stayed within their own bound, where the step
    /// bounds them, and the candidates number at most `bound`.
    pub(super) fn admits(&self, bound: u64) -> SimpleExpr {
        let candidates = Candidates::FIRST.within(bound);
        match self.rows() {
            Some(rows) => rows.within_and(candidates),
            None => candidates,
        }
    }

    /// The gate of the full walk of a statement bounded at `bound`: the rows
    /// passed their own bound, where the step bounds them, or the candidates
    /// number more than `bound`.
    pub(super) fn passes(&self, bound: u64) -> SimpleExpr {
        let candidates = Candidates::FIRST.beyond(bound);
        match self.rows() {
            Some(rows) => rows.beyond_or(candidates),
            None => candidates,
        }
    }

    /// The most Evolutions the full walk is trusted to visit in place of the
    /// candidates when the short walk's matches project the page full within
    /// them; `None` when the candidates are read whenever the short walk falls
    /// short.
    ///
    /// Only the window's read costs what it reads rather than what the
    /// filter keeps: it yields every Evolution written since the hour before
    /// the window's start, while the trigram, Scope path, bucket and extent
    /// reads yield close to the Evolutions their filter keeps.
    pub(super) const fn dense_walk(&self) -> Option<u32> {
        match self {
            CandidateStep::IdPattern(_) | CandidateStep::ScopePaths(..) | CandidateStep::GeometryBuckets(_) | CandidateStep::GeometryExtents(_) => None,
            CandidateStep::Window(_) => Some(WINDOW_DENSE_WALK),
        }
    }

    /// How PostgreSQL may plan the page.
    ///
    /// Every branch reads one access path whatever the request binds: the
    /// short walk and the full walk probe each Evolution in identifier order,
    /// and the generic plan reads the candidates from the step's own index
    /// whatever the value selects. Planning the page with its values costs
    /// several times the page's execution and at most trades that index for a
    /// sequential read of a small table, so the page keeps the generic plan.
    pub(super) const fn page_planning(&self) -> StatementPlanning {
        match self {
            // A gated-off branch still launches the workers of a Gather under
            // it, so the index reads run serially.
            CandidateStep::IdPattern(_)
            | CandidateStep::ScopePaths(..)
            | CandidateStep::GeometryBuckets(_)
            | CandidateStep::GeometryExtents(_)
            | CandidateStep::Window(_) => StatementPlanning::GenericGatedBranches,
        }
    }

    /// How the count is read.
    pub(super) const fn count_read(&self) -> CountRead {
        match self {
            CandidateStep::IdPattern(_) | CandidateStep::ScopePaths(..) | CandidateStep::GeometryBuckets(_) | CandidateStep::GeometryExtents(_) => {
                CountRead::Gated(COUNT_CANDIDATE_BOUND)
            }
            CandidateStep::Window(_) => CountRead::Walked,
        }
    }

    /// Whether the narrowed walk still tests the selector's pattern.
    pub(super) const fn pattern_test(&self) -> PatternTest {
        match self {
            CandidateStep::IdPattern(_) => PatternTest::Answered,
            CandidateStep::ScopePaths(..) | CandidateStep::GeometryBuckets(_) | CandidateStep::GeometryExtents(_) | CandidateStep::Window(_) => {
                PatternTest::Tested
            }
        }
    }

    /// The CTEs of the candidates of `branch` a statement bounded at `bound`
    /// gates on, in the order they read each other: the index rows and their
    /// count where the step bounds them, then the candidates up to one past
    /// `bound` and their count. The candidates are surrogate keys over
    /// recorded rows alone, identifiers where the branch reads its queue. The
    /// geometry reads take the reference as `reading` says, which follows the
    /// planning of the statement they are part of.
    pub(super) fn counted_reads(&self, branch: &HistoryBranch, reading: ReferenceReading, bound: u64) -> Vec<CommonTableExpression> {
        let counted = |candidates| Candidates::FIRST.counted(bounded(candidates, bound));
        match self {
            CandidateStep::IdPattern(pattern) => counted(pattern_candidates(branch, pattern)).into(),
            CandidateStep::ScopePaths(scope_q, contributed) => counted(scope_candidates(branch, scope_q, contributed)).into(),
            CandidateStep::GeometryBuckets(buckets) => {
                let [stored_rows, rows_count] = BUCKET_ROWS.counted(buckets.rows(branch, reading));
                let [stored, count] = counted(buckets.candidates(branch, BUCKET_ROWS));
                vec![stored_rows, rows_count, stored, count]
            }
            CandidateStep::GeometryExtents(extents) => counted(extents.candidates(branch, reading)).into(),
            CandidateStep::Window(window) => counted(window.candidates(branch)).into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::stage1::{
        build_stage1_entity_ids,
        candidate_step::CandidateStep,
        query_fixture::{id_pattern, instant, near_query, on_axis, opened, recorded_stage1, sensor_names, sensors},
    };
    use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
        page_window::PageWindow,
        scope::scope_query::ScopeQuery,
        temporal::window::TimeInterval,
    };
    use andromeda_postgresql_query::history_source::HistoryBranch;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning};
    use pretty_assertions::assert_eq;

    /// Clause 5.7.4.4 refuses a query without a temporal query, so a `q`
    /// query always carries a window, and the window's step is the one it
    /// takes.
    #[test]
    fn a_q_filter_takes_no_step_of_its_own() {
        let mut compiled = opened(sensors());
        compiled.entities.q = Some(CompiledFilter::new(
            EXAMPLE_NAMESPACE
                .expanded(
                    "\"https://uri.etsi.org/ngsi-ld/default-context/temperature\">99"
                        .parse::<Filter<Written>>()
                        .expect("valid q"),
                )
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        ));
        let stage1 = build_stage1_entity_ids(
            &HistoryBranch::live_recorded(),
            &compiled,
            &PageWindow::offset(20, 0),
            CountPolicy::Emit,
            &sensor_names(),
        )
        .expect("valid temporal query");
        assert_eq!(stage1.planning, StatementPlanning::GenericGatedBranches);
        let page = stage1.select;
        assert_statement_snapshot!("candidate-step-a-q-filter-takes-no-step-of-its-own-1", page);
        let count = stage1.count.expect("count requested");
        assert_statement_snapshot!("candidate-step-a-q-filter-takes-no-step-of-its-own-2", count);
    }

    #[test]
    fn the_identifier_pattern_takes_precedence_over_the_scope_paths() {
        let mut compiled = id_pattern(Some("Sensor"), ".*:0123.*");
        compiled.entities.scope_q = Some("/city/moved1".parse::<ScopeQuery>().expect("valid scope query"));
        let statement = recorded_stage1(&compiled).select;
        assert_statement_snapshot!("candidate-step-the-identifier-pattern-takes-precedence-over-the-scope-paths", statement);
    }

    #[test]
    fn the_scope_paths_take_precedence_over_the_geometry_extents() {
        let mut compiled = on_axis(near_query(4.5, "2000"), TimeProp::Created);
        compiled.entities.scope_q = Some("/city/moved1".parse::<ScopeQuery>().expect("valid scope query"));
        let statement = recorded_stage1(&compiled).select;
        assert_statement_snapshot!("candidate-step-the-scope-paths-take-precedence-over-the-geometry-extents", statement);
    }

    #[test]
    fn the_scope_paths_take_precedence_over_the_geometry_buckets() {
        let mut compiled = near_query(4.5, "2000");
        compiled.entities.scope_q = Some("/city/moved1".parse::<ScopeQuery>().expect("valid scope query"));
        let statement = recorded_stage1(&compiled).select;
        assert_statement_snapshot!("candidate-step-the-scope-paths-take-precedence-over-the-geometry-buckets", statement);
    }

    #[test]
    fn the_geometry_buckets_take_precedence_over_the_geometry_extents() {
        let names = sensor_names();
        let near = near_query(4.5, "2000");
        let observed = CandidateStep::chosen(&near, &names).expect("renders");
        assert!(matches!(observed, Some(CandidateStep::GeometryBuckets(_))), "{observed:?}");
        let created = on_axis(near_query(4.5, "2000"), TimeProp::Created);
        let step = CandidateStep::chosen(&created, &names).expect("renders");
        assert!(matches!(step, Some(CandidateStep::GeometryExtents(_))), "{step:?}");
    }

    #[test]
    fn another_step_takes_precedence_over_the_window() {
        let mut compiled = sensors();
        compiled.window.timeproperty = TimeProp::Modified;
        compiled.window.interval = TimeInterval::After(instant("2026-10-18T03:00:00Z"));
        compiled.entities.scope_q = Some("/city/moved1".parse::<ScopeQuery>().expect("valid scope query"));
        let statement = recorded_stage1(&compiled).select;
        assert_statement_snapshot!("candidate-step-another-step-takes-precedence-over-the-window", statement);
    }
}
