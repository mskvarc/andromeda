//! The verdict a gated statement stores on how a branch cuts its page from
//! one keyed read's candidates: by walking the selection in page order past
//! one hash of them, or by sorting them.
//!
//! A walk that keeps the members among the candidates stops once the page is
//! full, and passes about as many members per match as the members
//! outnumber the matches. The sorted cut looks every candidate up and probes
//! it before it cuts the window. Which costs less turns on how many the
//! candidates are, which only the bounded read finds, on how many of them
//! the walk keeps, which reading the first of them as the walk reads its
//! members estimates, and on how many members the selection holds, which the census
//! counts, so the statement weighs them once and stores the verdict as a
//! one-row CTE beside the candidates' stored count, which the gates of both
//! branches read.

use crate::one_time_gate::{candidates::Candidates, materialized};
use andromeda_postgresql_seaquery::{cast::cast, pg_type::PostgresType, scalar_subquery::scalar_subquery};
use sea_query::{Alias, CommonTableExpression, Expr, ExprTrait, Func, Iden, Query, SelectStatement, SimpleExpr};

/// How many of a read's candidates the verdict reads as the walk reads its
/// members, the first the stored read holds, to estimate the share of them
/// the walk keeps.
///
/// The sample is probed once, when the verdict is first read, which is only
/// once the bound held and every earlier step fell short.
pub const SAMPLED_CANDIDATES: u64 = 64;

/// The verdict on the cut of one keyed read's candidates, stored as
/// `<candidates>_cut` with the one column `"walks"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CutChoice(Candidates);

impl CutChoice {
    /// The verdict on the cut of `candidates`.
    #[must_use]
    pub const fn of(candidates: Candidates) -> CutChoice {
        CutChoice(candidates)
    }

    /// `SELECT <column> FROM <name> LIMIT 64`: the candidates the verdict
    /// samples, the first [`SAMPLED_CANDIDATES`] the stored read holds, in
    /// the key column the walk probes them by.
    #[must_use]
    pub fn sample(self, column: impl Iden + 'static) -> SelectStatement {
        let mut sample = self.0.keys(column);
        sample.limit(SAMPLED_CANDIDATES);
        sample
    }

    /// `<name>_cut AS MATERIALIZED (SELECT "counted" * "counted" * (<kept>) *
    /// <candidate_weight> > (<members>)::numeric * <member_weight> *
    /// LEAST("counted", 64) AS "walks" FROM <name>_count)`, after the
    /// candidates' stored count.
    ///
    /// `kept` counts the candidates of the [`CutChoice::sample`] the walk
    /// keeps, members of the selection the rest of the filter keeps, so the
    /// candidates hold about `counted * kept / sampled` matches, `sampled` the `LEAST("counted", 64)` the sample
    /// holds. Spread through the members, the matches come one in `members /
    /// matches`, and a walk passes as many members for each match the page
    /// needs, `member_weight` charging each member it passes for every such
    /// match. The sorted cut costs `candidate_weight` per candidate. The walk
    /// wins when `members * member_weight * sampled / (counted * kept)` stays
    /// below `counted * candidate_weight`; multiplied out the test needs no
    /// division, and a read whose sample keeps no candidate never walks.
    /// `members` is one `bigint`, the census count of the selection's types,
    /// whose product with the weights can pass the largest `bigint`, so it is
    /// weighed as a `numeric`; the candidates' side stays within a `bigint`
    /// for any bound a page reads.
    #[must_use]
    pub fn stored(self, kept: SelectStatement, members: SelectStatement, candidate_weight: u64, member_weight: u64) -> CommonTableExpression {
        let members = cast(scalar_subquery(members), PostgresType::Numeric);
        let verdict = self.0.count().derived(
            |counted| {
                let sampled: SimpleExpr = Func::least([counted.clone(), Expr::val(SAMPLED_CANDIDATES)]).into();
                let sorting = counted.clone().mul(counted).mul(scalar_subquery(kept)).mul(candidate_weight);
                sorting.gt(members.mul(member_weight).mul(sampled))
            },
            Walks,
        );
        materialized(verdict, self.iden())
    }

    /// `CASE WHEN (SELECT "counted" FROM <name>_count) > <bound> THEN FALSE
    /// ELSE (SELECT "walks" FROM <name>_cut) END`: the bounded read holds
    /// every candidate and the verdict walks them.
    ///
    /// The `CASE` reads the verdict only once the bound held, so a read past
    /// its bound never weighs its candidates against the census. Written last
    /// among a branch's gates, it is tested last: PostgreSQL charges each
    /// one-time condition once, at startup, so their per-row costs tie and
    /// its stable sort by that cost keeps the written order, and the verdict
    /// and the candidates it counts are read only once every earlier step
    /// fell short.
    #[must_use]
    pub fn walked(self, bound: u64) -> SimpleExpr {
        self.within_and(bound, Query::select().column(Walks).from(self.iden()).take())
    }

    /// `CASE WHEN (SELECT "counted" FROM <name>_count) > <bound> THEN FALSE
    /// ELSE (SELECT NOT "walks" FROM <name>_cut) END`: the bounded read holds
    /// every candidate and the verdict sorts them, tested in the order
    /// [`CutChoice::walked`] tests its own.
    #[must_use]
    pub fn sorted(self, bound: u64) -> SimpleExpr {
        self.within_and(bound, Query::select().expr(Expr::col(Walks).not()).from(self.iden()).take())
    }

    /// `CASE WHEN (SELECT "counted" FROM <name>_count) > <bound> THEN FALSE
    /// ELSE (<verdict>) END`.
    fn within_and(self, bound: u64, verdict: SelectStatement) -> SimpleExpr {
        Expr::case(self.0.beyond(bound), false).finally(scalar_subquery(verdict)).into()
    }

    /// The CTE's name.
    fn iden(self) -> Alias {
        Alias::new(format!("{}_cut", self.0.iden().unquoted()))
    }
}

/// The one column of a [`CutChoice`]: whether the branch walks the selection
/// past the candidates rather than sorting them.
#[derive(Iden, Clone, Copy)]
#[iden = "walks"]
struct Walks;

#[cfg(test)]
mod tests {
    use crate::one_time_gate::{candidates::Candidates, cut_choice::CutChoice};
    use andromeda_postgresql_schema::current::Entities;
    use andromeda_postgresql_seaquery::{aggregate::count_all, assert_statement_snapshot};
    use sea_query::{Alias, Expr, Query, WithClause};

    /// The verdict reads the candidates' stored count, the share of a sample
    /// of them a stub probe keeps and the members a stub census counts,
    /// weighed by the stub weights this test passes in, 900 per candidate
    /// and 1 616 per member, which are not the broker's weights.
    #[test]
    fn the_verdict_is_stored_once_beside_the_count() {
        let candidates = Candidates::at(1);
        let choice = CutChoice::of(candidates);
        let [stored, count] = candidates.counted(Query::select().column(Entities::EntityKey).from(Entities::Table).take());
        let kept = Query::select()
            .expr(count_all())
            .from_subquery(choice.sample(Entities::EntityKey), Alias::new("sample"))
            .and_where(Expr::col(Alias::new("probe")))
            .take();
        let census = Query::select().expr(Expr::val(20_000_i64)).from(Alias::new("census")).take();
        let verdict = choice.stored(kept, census, 900, 1_616);
        let gated = Query::select()
            .expr(Expr::val(1))
            .with_cte(WithClause::new().cte(stored).cte(count).cte(verdict).to_owned())
            .take();
        assert_statement_snapshot!("cut-choice-the-verdict-is-stored-once-beside-the-count", gated);
    }

    #[test]
    fn each_gate_tests_the_bound_before_the_verdict() {
        let choice = CutChoice::of(Candidates::at(1));
        let gates = Query::select().expr(choice.walked(10_000)).expr(choice.sorted(10_000)).take();
        assert_statement_snapshot!("cut-choice-each-gate-tests-the-bound-before-the-verdict", gates);
    }
}
