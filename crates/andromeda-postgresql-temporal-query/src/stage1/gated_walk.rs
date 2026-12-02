//! The stage 1 page a candidate step cuts.
//!
//! Left the choice, the planner either walks the Evolutions in identifier
//! order and probes each one, or reads the step's index and sorts what it
//! yields, and it cannot price the term the index answers. The statement
//! therefore tries up to four ways, and a gate on what the earlier ones found
//! switches each later one off:
//!
//! 1. the short walk: the first Evolutions of the walk in identifier order,
//!    from where the page starts, each probed for every filter, at most as
//!    many kept as the page needs. A term most Evolutions pass fills the page
//!    here. A page needing more matches than the short walk visits
//!    Evolutions cannot fill there: its statement keeps the short walk only
//!    for a step whose dense walk projects beyond it, when the walk's matches
//!    can project the page full within the dense walk, and otherwise holds
//!    none and lets its candidates decide alone;
//! 2. the continuation, for a step with a dense walk: when the short walk's
//!    matches project the page full within the dense walk but do not fill
//!    it, the Evolutions after the short walk's up to the dense walk, probed
//!    the same way, and the page answered from both walks once they hold what
//!    it needs;
//! 3. the candidates: read up to one past the step's bound, and the page cut
//!    from the walk narrowed to them when they number at most the bound and,
//!    for a step that bounds the index rows it names them from, those rows
//!    stayed within their own bound, every filter the step does not answer
//!    tested on what it yields;
//! 4. the full walk: every filter tested on every Evolution, when more
//!    candidates or rows qualify.
//!
//! The short walk and the continuation each cut the Evolutions under an inner
//! `LIMIT`, which keeps them on an ordered nested loop that stops at the
//! page's last match. The full walk has no such limit, and its plan may sort
//! every in-window instance before its first probe, so only the bound opens
//! it.
//!
//! Each way is one branch of a `UNION ALL` behind a one-time gate, and every
//! branch orders and cuts the same window, so whichever runs returns the page
//! the plain statement returns.

use crate::{
    alias::EntityIdColumn,
    stage1::{
        candidate_step::CandidateStep,
        dense_continuation::DenseContinuation,
        entity_conditions::{PatternTest, build_entity_conditions_for_temporal},
        evolution_walk::{Among, evolution_rows},
        selected_ids,
        walk_span::{WalkSpan, span_matches},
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
use sea_query::{Condition, Expr, SelectStatement, SimpleExpr, UnionType, WithClause};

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
    let walks = BoundedWalks::of(step, need);
    let gates = Gates::of(step, walks, need);

    let mut ctes = WithClause::new();
    match walks {
        BoundedWalks::Absent => {}
        BoundedWalks::Short | BoundedWalks::Continued(_) => {
            let span = WalkSpan {
                skipped: 0,
                visited: step.short_walk(),
            };
            let (short, _) = span_matches(walked.paged.clone(), whole.clone(), in_window(), window, span, need);
            let [short, short_count] = WalkMatches::Short.counted(short);
            ctes.cte(short).cte(short_count);
        }
    }
    if let BoundedWalks::Continued(continuation) = walks {
        for cte in continuation.counted(walked.paged.clone(), whole.clone(), in_window(), window) {
            ctes.cte(cte);
        }
    }

    let mut indexed = selected_ids(narrowed.paged, gates.indexed.into_iter().fold(residual, Condition::add), in_window());
    let read_order = apply_identifier_window(&mut indexed, Expr::col((E, Entities::Id)), window);
    let mut walk = selected_ids(walked.paged, gates.walk.into_iter().fold(whole, Condition::add), in_window());
    apply_identifier_window(&mut walk, Expr::col((E, Entities::Id)), window);

    let mut union = match walks.answered_by() {
        Some(matches) => {
            let mut union = wrapped(answered(matches, window, read_order, need), "answered");
            union.union(UnionType::All, wrapped(indexed, "indexed"));
            union
        }
        None => wrapped(indexed, "indexed"),
    };
    for read in step.counted_reads(branch, reading, step.bound()) {
        ctes.cte(read);
    }
    union.union(UnionType::All, wrapped(walk, "walk")).with_cte(ctes);
    Ok((union.take(), read_order))
}

/// The branch that returns the page from what `matches` kept, when they
/// number at least the `need` the page has from where the walks start.
fn answered(matches: WalkMatches, window: &PageWindow, read_order: ReadOrder, need: u64) -> SelectStatement {
    let mut answered = matches.rows();
    answered
        .and_where(matches.at_least(need))
        .order_by(EntityIdColumn, sql_order(read_order.into()));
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

    /// The matches the answered branch reads: the continued walk's where the
    /// page continues, which holds the short walk's too; `None` without a
    /// walk.
    const fn answered_by(self) -> Option<WalkMatches> {
        match self {
            BoundedWalks::Absent => None,
            BoundedWalks::Short => Some(WalkMatches::Short),
            BoundedWalks::Continued(_) => Some(WalkMatches::Continued),
        }
    }
}

/// The one-time gates of the candidate branch and of the full walk, each a
/// list of conditions added to the branch's own.
#[derive(Debug)]
struct Gates {
    /// The candidate branch runs when every one holds.
    indexed: Vec<SimpleExpr>,
    /// The full walk runs when every one holds.
    walk: Vec<SimpleExpr>,
}

impl Gates {
    /// The gates of `step` behind `walks` for a page needing `need` matches.
    ///
    /// The candidates decide once the walks fall short, or alone when the
    /// page holds none: at most the bound and the candidate branch runs, past
    /// it the full walk. The continued walk holds the short walk's matches
    /// whether or not it walked on, so its count alone tells whether either
    /// walk answered. Its gates are a `CASE`: PostgreSQL orders a branch's
    /// one-time conditions by their cost, and only this order leaves the
    /// candidates unread when the walks answer.
    fn of(step: &CandidateStep<'_>, walks: BoundedWalks, need: u64) -> Gates {
        let bound = step.bound();
        match walks {
            BoundedWalks::Absent => Gates {
                indexed: vec![step.admits(bound)],
                walk: vec![step.passes(bound)],
            },
            BoundedWalks::Short => {
                let walked_short = WalkMatches::Short.fewer_than(need);
                Gates {
                    indexed: vec![walked_short.clone(), step.admits(bound)],
                    walk: vec![walked_short, step.passes(bound)],
                }
            }
            BoundedWalks::Continued(_) => {
                let answered = || WalkMatches::Continued.at_least(need);
                Gates {
                    indexed: vec![Expr::case(answered(), false).finally(step.admits(bound)).into()],
                    walk: vec![Expr::case(answered(), false).finally(step.passes(bound)).into()],
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::stage1::query_fixture::{id_pattern, recorded_stage1, square_query, stage1_on, within_the_hour};
    use andromeda_ngsi_ld_geometry::geo_rel::GeoRel;
    use andromeda_ngsi_ld_query::{page_window::PageWindow, temporal::compiled::CompiledTemporalQuery};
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
        assert_eq!(stage1.planning, StatementPlanning::GenericGatedBranches);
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
    /// page walks on over the next 350 Evolutions, needing at most 101 - 13 =
    /// 88 more matches, and is answered once both walks hold 101. Only then
    /// do the candidates decide, by their bound alone.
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
    /// find, so it holds neither walk and opens the full walk only past the
    /// candidates' bound.
    #[test]
    fn a_disjoint_page_past_its_dense_walk_lets_the_candidates_decide() {
        let statement = page_of_100(&square_query(GeoRel::Disjoint), 300);
        let sql = statement.to_string(PostgresQueryBuilder);
        assert!(!sql.contains("short_walk"), "{sql}");
        assert!(!sql.contains("continued_walk"), "{sql}");
        assert!(!sql.contains(r#"AS "answered""#), "{sql}");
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

    #[test]
    fn a_page_without_a_short_walk_keeps_one_candidate_branch_and_one_walk() {
        let statement = stage1_on(&HistoryBranch::live_recorded(), &id_pattern(None, ".*:0123.*"), &PageWindow::offset(4990, 20)).select;
        assert_statement_snapshot!("gated-walk-a-page-without-a-short-walk-keeps-one-candidate-branch-and-one-walk", statement);
    }
}
