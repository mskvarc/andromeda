//! The one row a gated statement stores to say how many rows one of its
//! reads holds, which every gate on that read reads instead of counting it.

use crate::one_time_gate::materialized;
use sea_query::{Asterisk, CommonTableExpression, DynIden, Expr, ExprTrait, Func, Iden, IntoIden, IntoTableRef, Query, SelectStatement, SimpleExpr};

/// The CTE holding how many rows one read of a gated statement holds, as its
/// one row, `"counted"`.
#[derive(Clone, Debug)]
pub(crate) struct StoredCount(DynIden);

impl StoredCount {
    /// The count stored as the CTE `name`.
    pub(crate) fn named(name: impl IntoIden) -> StoredCount {
        StoredCount(name.into_iden())
    }

    /// `<name> AS MATERIALIZED (SELECT COUNT(*) AS "counted" FROM <rows>)`:
    /// how many rows `rows` holds, counted once however many gates read it.
    pub(crate) fn of(self, rows: impl IntoTableRef) -> CommonTableExpression {
        let count = Query::select().expr_as(Func::count(Expr::col(Asterisk)), Counted).from(rows).take();
        materialized(count, self.0)
    }

    /// `<name> AS MATERIALIZED (SELECT "counted" FROM <rows>)`: the count a
    /// one-row CTE `rows` already holds as its `"counted"` column, stored on
    /// its own so every gate reads one narrow row.
    pub(crate) fn read_from(self, rows: impl IntoTableRef) -> CommonTableExpression {
        materialized(Query::select().column(Counted).from(rows).take(), self.0)
    }

    /// `(SELECT "counted" FROM <name>) <= <bound>`.
    pub(crate) fn at_most(self, bound: u64) -> SimpleExpr {
        self.read().lte(bound)
    }

    /// `(SELECT "counted" FROM <name>) > <bound>`.
    pub(crate) fn more_than(self, bound: u64) -> SimpleExpr {
        self.read().gt(bound)
    }

    /// `(SELECT "counted" FROM <name>) >= <least>`.
    pub(crate) fn at_least(self, least: u64) -> SimpleExpr {
        self.read().gte(least)
    }

    /// `(SELECT "counted" FROM <name>) < <below>`.
    pub(crate) fn fewer_than(self, below: u64) -> SimpleExpr {
        self.read().lt(below)
    }

    /// `(SELECT "counted" < <below> AND "counted" >= <least> FROM <name>)`:
    /// both tests on one read of the row, where two gates would plan a
    /// subquery each.
    pub(crate) fn between(self, least: u64, below: u64) -> SimpleExpr {
        let test = Expr::col(Counted).lt(below).and(Expr::col(Counted).gte(least));
        Query::select().expr(test).from(self.0).take().into()
    }

    /// `SELECT <value> AS <column> FROM <name>`: one value computed from the
    /// count, `value` handed the `"counted"` column to compute it from, as
    /// the one row of the column `column`.
    pub(crate) fn derived(self, value: impl FnOnce(SimpleExpr) -> SimpleExpr, column: impl IntoIden) -> SelectStatement {
        Query::select().expr_as(value(Expr::col(Counted)), column).from(self.0).take()
    }

    /// `(SELECT "counted" FROM <name>)`.
    fn read(self) -> SimpleExpr {
        Query::select().column(Counted).from(self.0).take().into()
    }
}

/// The one column of a [`StoredCount`]: how many rows its read holds.
#[derive(Iden, Clone, Copy)]
#[iden = "counted"]
pub(crate) struct Counted;

#[cfg(test)]
mod tests {
    use crate::one_time_gate::stored_count::StoredCount;
    use andromeda_postgresql_schema::current::Entities;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Query, WithClause};

    /// Each gate reads the one stored row, and the two tests of a range read
    /// it once between them.
    #[test]
    fn every_gate_reads_the_one_row_the_count_stores() {
        let count = || StoredCount::named("counted_rows");
        let gated = Query::select()
            .expr(count().at_most(10))
            .expr(count().more_than(10))
            .expr(count().at_least(5))
            .expr(count().fewer_than(5))
            .expr(count().between(2, 5))
            .with_cte(WithClause::new().cte(count().of(Entities::Table)).to_owned())
            .take();
        assert_statement_snapshot!("stored-count-every-gate-reads-the-one-row-the-count-stores", gated);
    }
}
