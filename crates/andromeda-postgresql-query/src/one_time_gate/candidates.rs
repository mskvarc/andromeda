//! The candidates one keyed read of a gated statement stores, the index rows
//! it names them from where it bounds those too, and the gates over how many
//! they are.

use crate::one_time_gate::{bounded, count_of, materialized, ordinal_name, stored_count::StoredCount};
use derive_more::Into;
use sea_query::{Alias, CommonTableExpression, Condition, Expr, ExprTrait, Iden, Query, SelectStatement, SimpleExpr};
use std::num::NonZeroUsize;

/// The CTE holding the candidates one keyed read yields, read up to one more
/// than the statement's bound for that read.
///
/// A statement names each read by its place in the order it tries them: the
/// first `candidates`, every later one `candidates_<n>`. A branch reads their
/// keys ([`Candidates::keys`]). A statement gated on how many they are stores
/// that count beside them as `<name>_count` ([`Candidates::counted`]), and
/// each gate reads it, so no gate counts the candidates themselves.
/// Candidates a statement tests with one gate at most are held as
/// [`OnceGatedCandidates`] instead, whose one gate counts them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidates(NonZeroUsize);

impl Candidates {
    /// The candidates of a statement's only read, or of the first it tries.
    pub const FIRST: Candidates = Candidates(NonZeroUsize::MIN);

    /// The candidates of the read at `position` in the order a statement
    /// tries them, the first at 0.
    #[must_use]
    pub const fn at(position: usize) -> Candidates {
        Candidates(NonZeroUsize::MIN.saturating_add(position))
    }

    /// `SELECT <column> FROM <name>`: the keys of the candidates, in the key
    /// column the walk they narrow carries.
    #[must_use]
    pub fn keys(self, column: impl Iden + 'static) -> SelectStatement {
        Query::select().column(column).from(self.iden()).take()
    }

    /// `<name> AS MATERIALIZED (<candidates>)`, for a statement that reads
    /// the candidates and gates nothing on how many they are.
    #[must_use]
    pub fn stored(self, candidates: SelectStatement) -> CommonTableExpression {
        materialized(candidates, self.iden())
    }

    /// `<name> AS MATERIALIZED (<candidates>)` and then `<name>_count AS
    /// MATERIALIZED (SELECT COUNT(*) AS "counted" FROM <name>)`, for a
    /// statement whose gates read how many the candidates are.
    #[must_use]
    pub fn counted(self, candidates: SelectStatement) -> [CommonTableExpression; 2] {
        [self.stored(candidates), self.count().of(self.iden())]
    }

    /// `(SELECT "counted" FROM <name>_count) <= <bound>`: the bounded read
    /// holds every candidate that qualifies.
    #[must_use]
    pub fn within(self, bound: u64) -> SimpleExpr {
        self.count().at_most(bound)
    }

    /// `(SELECT "counted" FROM <name>_count) > <bound>`: the bounded read
    /// stopped short of a candidate that qualifies.
    #[must_use]
    pub fn beyond(self, bound: u64) -> SimpleExpr {
        self.count().more_than(bound)
    }

    /// The index rows the read of these candidates takes before it names
    /// them, read up to one past `work_bound`.
    #[must_use]
    pub const fn rows(self, work_bound: u64) -> CandidateRows {
        CandidateRows {
            candidates: self,
            bound: work_bound,
        }
    }

    /// The CTE's name.
    pub(super) fn iden(self) -> Alias {
        ordinal_name("candidates", self.0)
    }

    /// The count of the candidates, stored as `<name>_count`.
    pub(super) fn count(self) -> StoredCount {
        StoredCount::named(Alias::new(format!("{}_count", self.iden().unquoted())))
    }
}

/// The CTE holding the index rows one keyed read takes before it names its
/// candidates, read up to one more than the read's work bound, beside its
/// stored count.
///
/// An index that yields several rows for one candidate bounds two things: the
/// rows it reads, the read's own work, and the candidates they name, the work
/// of the walk narrowed to them. The rows are stored as `<candidates>_rows`
/// and counted as `<candidates>_rows_count`; the candidates read them through
/// [`CandidateRows::distinct`], so a candidate many rows name is one
/// candidate. Rows cut short at the bound name only part of the candidates,
/// so every gate on the candidates tests the rows first, and a `CASE` fixes
/// that order inside one condition: PostgreSQL tests a branch's one-time
/// conditions in written order, and only rows tested before candidates leave
/// the candidates unread once the rows passed their bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CandidateRows {
    /// The candidates the rows name.
    candidates: Candidates,
    /// The most rows the read's gates admit. The read stops one past it.
    bound: u64,
}

impl CandidateRows {
    /// `<name> AS MATERIALIZED (<rows> LIMIT <bound> + 1)` and then
    /// `<name>_count AS MATERIALIZED (SELECT COUNT(*) AS "counted" FROM
    /// <name>)`, both ahead of the candidates that read them.
    #[must_use]
    pub fn counted(self, rows: SelectStatement) -> [CommonTableExpression; 2] {
        [materialized(bounded(rows, self.bound), self.iden()), self.count().of(self.iden())]
    }

    /// `SELECT DISTINCT <column> FROM <name>`: each key the rows hold once.
    #[must_use]
    pub fn distinct(self, column: impl Iden + 'static) -> SelectStatement {
        Query::select().distinct().column(column).from(self.iden()).take()
    }

    /// `CASE WHEN (SELECT "counted" FROM <name>_count) > <bound> THEN FALSE
    /// ELSE <candidates> END`: the rows stayed within their bound and
    /// `candidates`, a gate on the candidates they name, holds.
    #[must_use]
    pub fn within_and(self, candidates: SimpleExpr) -> SimpleExpr {
        Expr::case(self.count().more_than(self.bound), false).finally(candidates).into()
    }

    /// `CASE WHEN (SELECT "counted" FROM <name>_count) > <bound> THEN TRUE
    /// ELSE <candidates> END`: the rows stopped one past their bound, or
    /// `candidates`, a gate on the candidates they name, holds.
    #[must_use]
    pub fn beyond_or(self, candidates: SimpleExpr) -> SimpleExpr {
        Expr::case(self.count().more_than(self.bound), true).finally(candidates).into()
    }

    /// The CTE's name.
    fn iden(self) -> Alias {
        Alias::new(format!("{}_rows", self.candidates.iden().unquoted()))
    }

    /// The count of the rows, stored as `<name>_count`.
    fn count(self) -> StoredCount {
        StoredCount::named(Alias::new(format!("{}_rows_count", self.candidates.iden().unquoted())))
    }
}

/// The CTE holding the candidates of one keyed read a statement tests with
/// one gate at most, which counts them itself.
///
/// A count stored for a single gate adds a scan of its CTE to the plan and
/// spares no aggregate. The handle offers no gate that reads a stored count,
/// is neither `Copy` nor `Clone`, and storing the candidates consumes it, so
/// they are stored once and carry at most the one [`SoleGate`].
#[derive(Debug)]
pub struct OnceGatedCandidates(Candidates);

impl OnceGatedCandidates {
    /// The candidates of the read at `position` in the order a statement
    /// tries them, the first at 0, named as [`Candidates::at`] names them.
    #[must_use]
    pub const fn at(position: usize) -> OnceGatedCandidates {
        OnceGatedCandidates(Candidates::at(position))
    }

    /// `SELECT <column> FROM <name>`: the keys of the candidates, in the key
    /// column the walk they narrow carries.
    #[must_use]
    pub fn keys(&self, column: impl Iden + 'static) -> SelectStatement {
        self.0.keys(column)
    }

    /// `<name> AS MATERIALIZED (<candidates>)`, for a read no gate tests.
    #[must_use]
    pub fn stored(self, candidates: SelectStatement) -> CommonTableExpression {
        self.0.stored(candidates)
    }

    /// `<name> AS MATERIALIZED (<candidates>)` and its one gate,
    /// `(SELECT COUNT(*) FROM <name>) <= <bound>`: the bounded read holds
    /// every candidate that qualifies.
    #[must_use]
    pub fn gated_once(self, candidates: SelectStatement, bound: u64) -> (CommonTableExpression, SoleGate) {
        (self.0.stored(candidates), SoleGate(count_of(self.0.iden()).lte(bound)))
    }
}

/// The one gate on [`OnceGatedCandidates`], `(SELECT COUNT(*) FROM <name>) <=
/// <bound>`, which a statement places by converting it into its condition.
///
/// Neither `Copy` nor `Clone`, and the conversion takes it by value, so the
/// count it renders stands in one place.
#[derive(Debug, Into)]
#[into(Condition)]
pub struct SoleGate(SimpleExpr);

#[cfg(test)]
mod tests {
    use crate::one_time_gate::candidates::{Candidates, OnceGatedCandidates};
    use andromeda_postgresql_schema::current::Entities;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Asterisk, Iden, Query, WithClause};

    #[test]
    fn the_gate_admits_a_read_that_stayed_within_its_bound() {
        let gate = Query::select().expr(Candidates::FIRST.within(1000)).take();
        assert_statement_snapshot!("one-time-gate-the-gate-admits-a-read-that-stayed-within-its-bound", gate);
    }

    #[test]
    fn the_gate_past_the_bound_admits_a_read_that_stopped_short() {
        let gate = Query::select().expr(Candidates::FIRST.beyond(1000)).take();
        assert_statement_snapshot!("one-time-gate-the-gate-past-the-bound-admits-a-read-that-stopped-short", gate);
    }

    #[test]
    fn the_candidate_column_is_the_one_the_caller_names() {
        assert_statement_snapshot!(
            "one-time-gate-the-candidate-column-is-the-one-the-caller-names",
            Candidates::FIRST.keys(Entities::EntityKey)
        );
    }

    #[test]
    fn each_read_has_its_own_candidates() {
        assert_eq!(
            [0, 1, 2].map(|position| Candidates::at(position).iden().unquoted().to_owned()),
            ["candidates", "candidates_2", "candidates_3"]
        );
        assert_eq!(Candidates::at(0), Candidates::FIRST);
    }

    #[test]
    fn each_read_is_counted_under_its_own_name() {
        let gates = Query::select().expr(Candidates::at(0).within(5)).expr(Candidates::at(1).within(5)).take();
        assert_statement_snapshot!("candidates-each-read-is-counted-under-its-own-name", gates);
    }

    #[test]
    fn a_counted_read_stores_its_count_and_every_gate_reads_that_count() {
        let candidates = Candidates::at(1);
        let [stored, count] = candidates.counted(Query::select().column(Entities::EntityKey).from(Entities::Table).take());
        let gated = Query::select()
            .expr(candidates.within(10_000))
            .expr(candidates.beyond(10_000))
            .with_cte(WithClause::new().cte(stored).cte(count).to_owned())
            .take();
        assert_statement_snapshot!("candidates-a-counted-read-stores-its-count-and-every-gate-reads-that-count", gated);
    }

    /// The candidates read each stream key the rows hold once, and a gate on
    /// them is decided by the rows' count first.
    #[test]
    fn a_read_bounded_by_its_rows_stores_them_first_and_gates_on_them_first() {
        let candidates = Candidates::FIRST;
        let rows = candidates.rows(50_000);
        let [stored_rows, rows_count] = rows.counted(
            Query::select()
                .column(Alias::new("stream_key"))
                .from(Alias::new("temporal_stream_buckets"))
                .take(),
        );
        let [stored, count] = candidates.counted(rows.distinct(Alias::new("stream_key")));
        let gated = Query::select()
            .expr(rows.within_and(candidates.within(10_000)))
            .expr(rows.beyond_or(candidates.beyond(10_000)))
            .with_cte(WithClause::new().cte(stored_rows).cte(rows_count).cte(stored).cte(count).to_owned())
            .take();
        assert_statement_snapshot!("candidates-a-read-bounded-by-its-rows-stores-them-first-and-gates-on-them-first", gated);
    }

    #[test]
    fn a_read_gated_once_is_counted_by_its_one_gate() {
        let (stored, within) = OnceGatedCandidates::at(1).gated_once(Query::select().column(Entities::EntityKey).from(Entities::Table).take(), 10_000);
        let gated = Query::select()
            .column(Entities::EntityKey)
            .from(Entities::Table)
            .cond_where(within)
            .with_cte(WithClause::new().cte(stored).to_owned())
            .take();
        assert_statement_snapshot!("candidates-a-read-gated-once-is-counted-by-its-one-gate", gated);
    }

    #[test]
    fn a_read_no_gate_counts_stores_its_candidates_alone() {
        let stored = Query::select()
            .column(Asterisk)
            .from(Entities::Table)
            .with_cte(
                WithClause::new()
                    .cte(Candidates::FIRST.stored(Query::select().column(Entities::EntityKey).from(Entities::Table).take()))
                    .to_owned(),
            )
            .take();
        assert_statement_snapshot!("candidates-a-read-no-gate-counts-stores-its-candidates-alone", stored);
    }
}
