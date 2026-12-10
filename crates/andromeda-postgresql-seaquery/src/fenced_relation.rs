//! A staged relation read behind `OFFSET 0`, and the update that probes a
//! target relation once per staged row through it.
//!
//! PostgreSQL neither pulls a subquery carrying an `OFFSET` up into the
//! statement around it nor pushes that statement's conditions down into it, so
//! the staged rows are planned on their own and reach the join with the target
//! as a relation of a few rows. A join that equates every column of the
//! target's primary key with a staged column is then one probe of that key per
//! staged row, whatever the statistics of the target say about its size.
//!
//! The update logs a stored row's new version alone: an
//! `INSERT ... ON CONFLICT DO UPDATE` locks the conflicting row before it
//! updates it, and logs that lock as a record of its own.

use crate::pg_operator::PgBinaryOperator;
use sea_query::{DynIden, Expr, ExprTrait, IntoIden, Query, SelectStatement, SimpleExpr, TableRef, UpdateStatement};

/// A staged relation read behind `OFFSET 0` under an alias:
/// `(<select> OFFSET 0) AS <alias>`.
#[derive(Debug, Clone)]
pub struct FencedRelation {
    /// The staged rows, unfenced.
    select: SelectStatement,
    /// The alias the statement reads the rows under.
    alias: DynIden,
}

impl FencedRelation {
    /// The rows `select` yields, read under `alias`.
    pub fn new(select: SelectStatement, alias: impl IntoIden) -> FencedRelation {
        FencedRelation {
            select,
            alias: alias.into_iden(),
        }
    }

    /// A column of the staged rows, `<alias>.<column>`.
    pub fn column(&self, column: impl IntoIden) -> SimpleExpr {
        Expr::col((self.alias.clone(), column.into_iden()))
    }

    /// The relation as a table source: `(<select> OFFSET 0) AS <alias>`.
    #[must_use]
    pub fn table_ref(self) -> TableRef {
        let FencedRelation { mut select, alias } = self;
        select.offset(0);
        TableRef::SubQuery(Box::new(select), alias)
    }

    /// The update of `target`, whose columns are qualified by `target_name`,
    /// that sets each of `rewritten` from the staged column of the same name
    /// on the row whose `key` columns equal the staged row's, when the row's
    /// `rewritten` columns, as one row value, are distinct from the staged
    /// row's:
    ///
    /// ```sql
    /// UPDATE <target> SET <rewritten> = <alias>.<rewritten>, …
    /// FROM (<select> OFFSET 0) AS <alias>
    /// WHERE <target_name>.<key> = <alias>.<key> AND …
    ///   AND (<target_name>.<rewritten>, …) IS DISTINCT FROM (<alias>.<rewritten>, …)
    /// ```
    ///
    /// A row restated equal leaves no new heap or index tuple, and a staged
    /// row whose key matches no stored row updates nothing.
    #[must_use]
    pub fn probe_update(self, target: TableRef, target_name: &DynIden, key: &[DynIden], rewritten: &[DynIden]) -> UpdateStatement {
        let stored = |column: &DynIden| Expr::col((target_name.clone(), column.clone()));
        let mut update = Query::update();
        update.table(target);
        for column in rewritten {
            update.value(column.clone(), self.column(column.clone()));
        }
        for column in key {
            update.and_where(stored(column).equals((self.alias.clone(), column.clone())));
        }
        let current = Expr::tuple(rewritten.iter().map(stored));
        let staged = Expr::tuple(rewritten.iter().map(|column| self.column(column.clone())));
        update.and_where(current.distinct_from(staged));
        update.from(self.table_ref());
        update
    }
}

#[cfg(test)]
mod tests {
    use crate::fenced_relation::FencedRelation;
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, DynIden, Expr, ExprTrait, IntoIden, PostgresQueryBuilder, Query, TableName, TableRef};

    fn staged() -> FencedRelation {
        FencedRelation::new(
            Query::select()
                .columns([Alias::new("k"), Alias::new("c"), Alias::new("v")])
                .from(Alias::new("rows"))
                .and_where(Expr::col(Alias::new("v")).gt(7))
                .take(),
            Alias::new("staged"),
        )
    }

    fn names(names: &[&str]) -> Vec<DynIden> {
        names.iter().map(|name| Alias::new(*name).into_iden()).collect()
    }

    fn target() -> TableRef {
        TableRef::Table(TableName::from((Alias::new("snap_5"), Alias::new("t"))), None)
    }

    #[test]
    fn a_fenced_relation_reads_its_rows_behind_offset_zero_under_its_alias() {
        let (sql, values) = Query::select()
            .expr(staged().column(Alias::new("k")))
            .from(staged().table_ref())
            .take()
            .build(PostgresQueryBuilder);
        assert_eq!(
            sql,
            r#"SELECT "staged"."k" FROM (SELECT "k", "c", "v" FROM "rows" WHERE "v" > $1 OFFSET $2) AS "staged""#
        );
        assert_eq!(values.0.len(), 2, "{sql}");
    }

    /// Every key column is equated with the staged column of its name, so the
    /// update is a probe of the key per staged row, and only a row the guard
    /// finds differing is rewritten.
    #[test]
    fn a_probe_update_matches_by_the_key_and_rewrites_a_differing_row_alone() {
        let target_name = Alias::new("t").into_iden();
        let (sql, _) = staged()
            .probe_update(target(), &target_name, &names(&["k"]), &names(&["c", "v"]))
            .build(PostgresQueryBuilder);
        assert_eq!(
            sql,
            concat!(
                r#"UPDATE "snap_5"."t" SET "c" = "staged"."c", "v" = "staged"."v" "#,
                r#"FROM (SELECT "k", "c", "v" FROM "rows" WHERE "v" > $1 OFFSET $2) AS "staged" "#,
                r#"WHERE "t"."k" = "staged"."k" AND (("t"."c", "t"."v") IS DISTINCT FROM ("staged"."c", "staged"."v"))"#
            )
        );
    }
}
