//! The stage 1 page a candidate step cuts.
//!
//! Left the choice, the planner either walks the Evolutions in identifier
//! order and probes each one, or reads the step's index and sorts what it
//! yields, and it cannot price the term the index answers. The statement
//! therefore tries up to four ways, and a gate on what the earlier ones found
//! switches each later one off:
//!
//! 1. the short walk: the first Evolutions of the walk in identifier order,
//!    from where the page starts, each probed for every filter, their matches
//!    counted up to the page's need. A term most Evolutions pass fills the
//!    page here. A page needing more matches than the short walk visits
//!    Evolutions cannot fill there: its statement keeps the short walk only
//!    for a step whose dense walk projects beyond it, when the walk's matches
//!    can project the page full within the dense walk, and otherwise holds
//!    none and lets its candidates decide alone;
//! 2. the continuation, for a step with a dense walk: when the short walk's
//!    matches project the page full within the dense walk but do not fill
//!    it, the Evolutions after the short walk's up to the dense walk, probed
//!    the same way and counted with the short walk's matches, and the page
//!    answered from the walk once they reach what it needs;
//! 3. the candidates: read up to one past the step's bound, and the page cut
//!    from the walk narrowed to them when they number at most the bound and,
//!    for a step that bounds the index rows it names them from, those rows
//!    stayed within their own bound, every filter the step does not answer
//!    tested on what it yields;
//! 4. the full walk: every filter tested on every Evolution, when more
//!    candidates or rows qualify.
//!
//! The short walk, the continuation and the full walk are one walk, stored
//! once and read as far as each needs: the short walk and the continuation
//! count its matches among its first Evolutions, and the answered branch
//! takes the page from its first matches, whether the counts filled the page
//! or the bound opened the full walk. The statement holds two branches in a
//! `UNION ALL`, the answered one and the candidate one, each behind a
//! one-time gate, and both order and cut the same window, so whichever runs
//! returns the page the plain statement returns.

use crate::{
    alias::EntityIdColumn,
    stage1::{
        candidate_step::CandidateStep,
        dense_continuation::DenseContinuation,
        entity_conditions::{PatternTest, build_entity_conditions_for_temporal},
        evolution_walk::{Among, evolution_rows},
        selected_ids,
        walk_visits::{first_matches, matches_among, stored_walk},
        window_match::window_match,
    },
};
use andromeda_ngsi_ld_query::{
    page_window::{PageStart, PageWindow},
    read_order::ReadOrder,
    temporal::compiled::CompiledTemporalQuery,
};
use andromeda_postgresql_query::{
    entity_ordering::sql_order,
    error::RenderError,
    geo_reference::ReferenceReading,
    history_source::{BesideComparison, HistoryBranch},
    one_time_gate::{walk_matches::WalkMatches, wrapped},
    page_window::apply_identifier_window,
    query_names::QueryNames,
};
use andromeda_postgresql_schema::current::{E, Entities};
use sea_query::{CommonTableExpression, Expr, SelectStatement, SimpleExpr, UnionType, WithClause};

/// The page of stage 1 that `step` cuts, and the order its identifiers come
/// back in.
///
/// # Errors
///
/// Fails as rendering the plain page fails.
pub(super) fn gated_walk(
    branch: &HistoryBranch,
    compiled: &CompiledTemporalQuery,
    window: &PageWindow,
    names: &QueryNames,
    step: &CandidateStep<'_>,
) -> Result<(SelectStatement, ReadOrder), RenderError> {
    let in_window = || window_match(branch, compiled, names, BesideComparison::Identifier);
    let reading = ReferenceReading::under(step.page_planning());
    let walked = evolution_rows(branch, compiled, names, Among::Every);
    let whole = build_entity_conditions_for_temporal(branch, compiled, names, walked.type_test, PatternTest::Tested, reading)?;
    let narrowed = evolution_rows(branch, compiled, names, Among::Candidates);
    let residual = build_entity_conditions_for_temporal(branch, compiled, names, narrowed.type_test, step.pattern_test(), reading)?;

    let need = window.need();
    let bound = step.bound();
    let walks = BoundedWalks::of(step, need);

    let mut ctes = WithClause::new();
    ctes.cte(stored_walk(walked.paged, whole.add_option(in_window()), window));
    for count in walks.counts(step.short_walk(), need) {
        ctes.cte(count);
    }
    for read in step.counted_reads(branch, reading, bound) {
        ctes.cte(read);
    }

    let indexed_gate = walks.gate(GatedBranch::Indexed, need, || step.admits(bound));
    let mut indexed = selected_ids(narrowed.paged, residual.add(indexed_gate), in_window());
    let read_order = apply_identifier_window(&mut indexed, Expr::col((E, Entities::Id)), window);
    let answered_gate = walks.gate(GatedBranch::Answered, need, || step.passes(bound));

    let mut union = wrapped(answered(answered_gate, window, read_order, need), "answered");
    union.union(UnionType::All, wrapped(indexed, "indexed")).with_cte(ctes);
    Ok((union.take(), read_order))
}

/// The branch that returns the page from the walk's first `need` matches,
/// the page's need from where the walk starts, when `gate` holds.
///
/// The matches are cut before they are sorted, so the sort never pulls more
/// of the walk than the page needs; the walk yields them in the window's
/// order already.
fn answered(gate: SimpleExpr, window: &PageWindow, read_order: ReadOrder, need: u64) -> SelectStatement {
    let mut answered = wrapped(first_matches(gate, need), "first_matches");
    answered.order_by(EntityIdColumn, sql_order(read_order.into()));
    match window.start {
        PageStart::Offset(offset) => {
            answered.offset(u64::from(offset));
        }
        PageStart::Cursor(_) => {}
    }
    answered.limit(u64::from(window.limit));
    answered
}

/// The bounded walks a page tries before its candidates.
#[derive(Debug, Clone, Copy)]
enum BoundedWalks {
    /// None: the page needs more matches than the short walk visits
    /// Evolutions, and no continuation projects it.
    Absent,
    /// The short walk alone, visiting at least as many Evolutions as the page
    /// needs matches.
    Short,
    /// The short walk and its continuation.
    Continued(DenseContinuation),
}

impl BoundedWalks {
    /// The walks of `step` for a page needing `need` matches.
    ///
    /// A short walk visiting fewer Evolutions than the page needs cannot fill
    /// it, so it runs only when the step's continuation projects such a page.
    fn of(step: &CandidateStep<'_>, need: u64) -> BoundedWalks {
        let short = step.short_walk();
        match step.dense_walk().and_then(|dense| DenseContinuation::of(dense, short, need)) {
            Some(continuation) => BoundedWalks::Continued(continuation),
            None if need <= u64::from(short) => BoundedWalks::Short,
            None => BoundedWalks::Absent,
        }
    }

    /// The counts the walks store, in the order their gates read them: the
    /// matches among the short walk's `short_walk` Evolutions, then those up
    /// to the dense walk, each up to the `need` of the page.
    fn counts(self, short_walk: u32, need: u64) -> Vec<CommonTableExpression> {
        let short = || WalkMatches::Short.counted_only(matches_among(short_walk, need));
        match self {
            BoundedWalks::Absent => Vec::new(),
            BoundedWalks::Short => vec![short()],
            BoundedWalks::Continued(continuation) => vec![short(), continuation.count()],
        }
    }

    /// The one-time gate of `branch` for a page needing `need` matches,
    /// `candidates` the step's gate of the branch on its bound, which decides
    /// once the walks fall short.
    ///
    /// The short walk answers the page when its count reaches the need. Short
    /// of the least matches that open the continuation, the candidates
    /// decide; past them, the continuation's count decides first. Every gate
    /// is a `CASE`: PostgreSQL orders a branch's one-time conditions by their
    /// cost, and only a `CASE` reads them in this order, so a count is read
    /// only where the one before it leaves the page undecided, and the
    /// candidates only where the walks fall short.
    fn gate(self, branch: GatedBranch, need: u64, candidates: impl Fn() -> SimpleExpr) -> SimpleExpr {
        let filled = || WalkMatches::Short.at_least(need);
        match self {
            BoundedWalks::Absent => candidates(),
            BoundedWalks::Short => Expr::case(filled(), branch.once_walked()).finally(candidates()).into(),
            BoundedWalks::Continued(continuation) => Expr::case(filled(), branch.once_walked())
                .case(WalkMatches::Short.fewer_than(continuation.least()), candidates())
                .case(WalkMatches::Continued.at_least(need), branch.once_walked())
                .finally(candidates())
                .into(),
        }
    }
}

/// A branch of the gated page.
#[derive(Debug, Clone, Copy)]
enum GatedBranch {
    /// The page taken from the walk's first matches: once the walks fill it,
    /// and as the full walk once the candidates pass the bound.
    Answered,
    /// The page cut from the candidates, while they stay within the bound.
    Indexed,
}

impl GatedBranch {
    /// The branch's gate once the walks filled the page: open for the
    /// answered branch, shut for the candidate branch.
    fn once_walked(self) -> SimpleExpr {
        match self {
            GatedBranch::Answered => Expr::val(true),
            GatedBranch::Indexed => Expr::val(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::stage1::query_fixture::{id_pattern, recorded_stage1, scope_query, square_query, stage1_on, within_the_hour};
    use andromeda_ngsi_ld_geometry::geo_rel::GeoRel;
    use andromeda_ngsi_ld_query::{
        filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
        page_window::PageWindow,
        temporal::compiled::CompiledTemporalQuery,
    };
    use andromeda_postgresql_query::history_source::HistoryBranch;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning};
    use pretty_assertions::assert_eq;
    use sea_query::{PostgresQueryBuilder, SelectStatement};

    /// The page of 100 of `compiled` over recorded rows after skipping
    /// `offset`, read with the one identifier past it that tells whether
    /// another page follows, so it needs `offset` + 101 matches.
    fn page_of_100(compiled: &CompiledTemporalQuery, offset: u32) -> SelectStatement {
        stage1_on(&HistoryBranch::live_recorded(), compiled, &PageWindow::offset(100, offset).with_lookahead()).select
    }

    /// The page of `idPattern=.*:0123.*` over the catalogue.
    fn catalogue_page() -> SelectStatement {
        recorded_stage1(&id_pattern(None, ".*:0123.*")).select
    }

    #[test]
    fn the_candidate_branch_keeps_the_window_match_and_drops_the_pattern() {
        let statement = catalogue_page();
        assert_statement_snapshot!("gated-walk-the-candidate-branch-keeps-the-window-match-and-drops-the-pattern", statement);
    }

    #[test]
    fn the_candidate_branch_orders_by_identifier_before_its_residual() {
        let statement = catalogue_page();
        assert_statement_snapshot!("gated-walk-the-candidate-branch-orders-by-identifier-before-its-residual", statement);
    }

    #[test]
    fn the_full_walk_keeps_the_pattern_past_the_bound() {
        let statement = catalogue_page();
        assert_statement_snapshot!("gated-walk-the-full-walk-keeps-the-pattern-past-the-bound", statement);
    }

    #[test]
    fn the_short_walk_tests_the_first_five_thousand_evolutions() {
        let statement = catalogue_page();
        assert_statement_snapshot!("gated-walk-the-short-walk-tests-the-first-five-thousand-evolutions", statement);
    }

    /// A Gather under a gated-off branch still launches its workers, so a
    /// page whose candidates are an index read runs serially.
    #[test]
    fn an_index_read_page_runs_serially() {
        let stage1 = recorded_stage1(&id_pattern(None, ".*:0123.*"));
        assert_eq!(stage1.planning, StatementPlanning::GenericSerial);
    }

    #[test]
    fn a_step_without_a_dense_walk_keeps_its_plain_gates() {
        let statement = catalogue_page();
        assert_statement_snapshot!("gated-walk-a-step-without-a-dense-walk-keeps-its-plain-gates", statement);
    }

    #[test]
    fn a_page_beyond_the_short_walk_holds_no_short_walk() {
        let statement = stage1_on(&HistoryBranch::live_recorded(), &id_pattern(None, ".*:0123.*"), &PageWindow::offset(4990, 20)).select;
        assert_statement_snapshot!("gated-walk-a-page-beyond-the-short-walk-holds-no-short-walk", statement);
    }

    /// The short walk of 50 cannot fill a page of 101, but 13 of its matches
    /// project the page full within the exclusion's dense walk of 400, so the
    /// page reads on over the next 350 Evolutions and is answered once the
    /// first 400 hold 101 matches. Only then do the candidates decide, by
    /// their bound alone.
    #[test]
    fn a_dense_disjoint_page_continues_its_short_walk_past_its_fiftieth_evolution() {
        let statement = page_of_100(&square_query(GeoRel::Disjoint), 0);
        assert_statement_snapshot!(
            "gated-walk-a-dense-disjoint-page-continues-its-short-walk-past-its-fiftieth-evolution",
            statement
        );
    }

    /// A page needing 401 projects full within the exclusion's dense walk of
    /// 400 only from 51 short-walk matches, more than the short walk of 50 can
    /// find, so it counts neither walk and reads the walk only past the
    /// candidates' bound.
    #[test]
    fn a_disjoint_page_past_its_dense_walk_lets_the_candidates_decide() {
        let statement = page_of_100(&square_query(GeoRel::Disjoint), 300);
        let sql = statement.to_string(PostgresQueryBuilder);
        assert!(!sql.contains("short_walk_count"), "{sql}");
        assert!(!sql.contains("continued_walk_count"), "{sql}");
        assert!(sql.contains(r#""dense_walk"."matched" AND (CASE WHEN"#), "{sql}");
        assert_statement_snapshot!("gated-walk-a-disjoint-page-past-its-dense-walk-lets-the-candidates-decide", statement);
    }

    /// A cover's candidates are close to the Evolutions it keeps, so a page
    /// its short walk of 50 cannot fill lets them decide alone.
    #[test]
    fn a_within_page_of_100_keeps_no_short_walk() {
        let statement = page_of_100(&within_the_hour(), 0);
        let sql = statement.to_string(PostgresQueryBuilder);
        assert!(!sql.contains("short_walk"), "{sql}");
        assert_statement_snapshot!("gated-walk-a-within-page-of-100-keeps-no-short-walk", statement);
    }

    /// A `q` term on an Attribute nothing ever wrote keeps no Evolution, so
    /// the walk tests that once in its own `WHERE`: false, the walk visits
    /// no Evolution, every count is 0 and the answered branch reads nothing.
    #[test]
    fn a_page_whose_filter_no_evolution_can_pass_walks_no_evolution() {
        let mut compiled = scope_query("/city/moved1");
        compiled.entities.q = Some(CompiledFilter::new(
            EXAMPLE_NAMESPACE
                .expanded("\"https://example.com/never-written\">50".parse::<Filter<Written>>().expect("valid q"))
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        ));
        let statement = recorded_stage1(&compiled).select;
        let sql = statement.to_string(PostgresQueryBuilder);
        assert!(sql.contains(r#"ORDER BY "e"."id" ASC OFFSET 0) AS "e" WHERE FALSE)"#), "{sql}");
        assert_statement_snapshot!("gated-walk-a-page-whose-filter-no-evolution-can-pass-walks-no-evolution", statement);
    }

    #[test]
    fn a_page_without_a_short_walk_keeps_one_candidate_branch_and_one_walk() {
        let statement = stage1_on(&HistoryBranch::live_recorded(), &id_pattern(None, ".*:0123.*"), &PageWindow::offset(4990, 20)).select;
        assert_statement_snapshot!("gated-walk-a-page-without-a-short-walk-keeps-one-candidate-branch-and-one-walk", statement);
    }
}
