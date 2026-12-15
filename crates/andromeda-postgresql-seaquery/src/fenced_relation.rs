//! A staged relation read behind `OFFSET 0`, and the update and the deletion
//! that reach a target relation once per staged row through it.
//!
//! PostgreSQL neither pulls a subquery carrying an `OFFSET` up into the
//! statement around it nor pushes that statement's conditions down into it, so
//! the staged rows are planned on their own and reach the join with the target
//! as a relation of a few rows. A join that equates every column of the
//! target's primary key with a staged column is then one probe of that key per
//! staged row, whatever the statistics of the target say about its size. A
//! join that equates the leading key columns and tests the last against a key
//! set the staged row bounds is one index scan per staged row.
//!
//! The update logs a stored row's new version alone: an
//! `INSERT ... ON CONFLICT DO UPDATE` locks the conflicting row before it
//! updates it, and logs that lock as a record of its own.
//!
//! A deletion names the staged rows in its `USING` list, which lists
//! relations by name alone ([`crate::delete_using`]), so they are read as a
//! common table expression marked `NOT MATERIALIZED`. PostgreSQL folds such a
//! side-effect-free `SELECT` into the query that reads it, so the deletion
//! reads `(<select> OFFSET 0) AS <alias>` behind the same fence.

use crate::{pg_array::any, pg_operator::PgBinaryOperator};
use sea_query::{CommonTableExpression, DeleteStatement, DynIden, Expr, ExprTrait, IntoIden, Query, SelectStatement, SimpleExpr, TableRef, UpdateStatement};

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
    /// that sets each column of `rewritten` to the value beside it, which may
    /// read the staged row and the target row, on the row whose `key` columns
    /// equal the staged row's, when the row's `rewritten` columns, as one row
    /// value, are distinct from those values:
    ///
    /// ```sql
    /// UPDATE <target> SET <rewritten> = <value>, …
    /// FROM (<select> OFFSET 0) AS <alias>
    /// WHERE <target_name>.<key> = <alias>.<key> AND …
    ///   AND (<target_name>.<rewritten>, …) IS DISTINCT FROM (<value>, …)
    /// ```
    ///
    /// A value is most often the staged column of the same name,
    /// [`FencedRelation::column`]. A row restated equal leaves no new heap or
    /// index tuple, and a staged row whose key matches no stored row updates
    /// nothing.
    #[must_use]
    pub fn probe_update(self, target: TableRef, target_name: &DynIden, key: &[DynIden], rewritten: Vec<(DynIden, SimpleExpr)>) -> UpdateStatement {
        let stored = |column: &DynIden| Expr::col((target_name.clone(), column.clone()));
        let mut update = Query::update();
        update.table(target);
        let mut current = Vec::with_capacity(rewritten.len());
        let mut staged = Vec::with_capacity(rewritten.len());
        for (column, value) in rewritten {
            update.value(column.clone(), value.clone()); // clone: the value is both set and compared.
            current.push(stored(&column));
            staged.push(value);
        }
        for column in key {
            update.and_where(stored(column).equals((self.alias.clone(), column.clone())));
        }
        update.and_where(Expr::tuple(current).distinct_from(Expr::tuple(staged)));
        update.from(self.table_ref());
        update
    }

    /// The relation as a common table expression named by its alias, folded
    /// into the query that reads it:
    /// `<alias> AS NOT MATERIALIZED (<select> OFFSET 0)`.
    #[must_use]
    pub fn common_table(self) -> CommonTableExpression {
        let FencedRelation { mut select, alias } = self;
        select.offset(0);
        CommonTableExpression::new().table_name(alias).materialized(false).query(select).to_owned()
    }

    /// The deletion of the rows of `target`, rendered under `target_alias`,
    /// whose `key` columns equal those of a staged row and whose `member`
    /// column is an element of the array `key_set`, which may read the staged
    /// row's columns:
    ///
    /// ```sql
    /// DELETE FROM <target> AS <target_alias>
    /// WHERE <target_alias>.<key> = <alias>.<key> AND …
    ///   AND <target_alias>.<member> = ANY(<key_set>)
    /// ```
    ///
    /// The statement holding it lists [`FencedRelation::common_table`] and
    /// joins it through [`DeleteUsing`](crate::delete_using::DeleteUsing),
    /// `USING <alias>` after `target_alias`. Where `key` and `member` are the
    /// columns of an index, `= ANY` over an array that refers to the staged row
    /// is an index condition of a scan parameterized by that row: PostgreSQL
    /// sorts and deduplicates the array on each rescan and walks the index
    /// leaves across its elements, descending again only past the current
    /// page, so one staged row costs at most one descent per element and about
    /// one range walk where its elements sit together. A staged row whose key
    /// set matches no stored row deletes nothing.
    #[must_use]
    pub fn key_set_delete(&self, target: TableRef, target_alias: &DynIden, key: &[DynIden], member: &DynIden, key_set: SimpleExpr) -> DeleteStatement {
        let mut delete = Query::delete();
        delete.from_table(target.alias(target_alias.clone()));
        for column in key {
            delete.and_where(Expr::col((target_alias.clone(), column.clone())).equals((self.alias.clone(), column.clone())));
        }
        delete.and_where(Expr::col((target_alias.clone(), member.clone())).eq(any(key_set)));
        delete
    }
}

#[cfg(test)]
mod tests {
    use crate::{delete_using::DeleteUsing, fenced_relation::FencedRelation, statement::rendering::Rendered};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, CommonTableExpression, DynIden, Expr, ExprTrait, IntoIden, PostgresQueryBuilder, Query, TableName, TableRef, WithClause};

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
    /// finds differing is rewritten, each column set to and compared with its
    /// value, which may read the target row beside the staged one.
    #[test]
    fn a_probe_update_matches_by_the_key_and_rewrites_a_differing_row_alone() {
        let target_name = Alias::new("t").into_iden();
        let staged = staged();
        let rewritten = vec![
            (Alias::new("c").into_iden(), staged.column(Alias::new("c"))),
            (
                Alias::new("v").into_iden(),
                Expr::col((Alias::new("t"), Alias::new("v"))).add(staged.column(Alias::new("v"))),
            ),
        ];
        let (sql, _) = staged
            .probe_update(target(), &target_name, &names(&["k"]), rewritten)
            .build(PostgresQueryBuilder);
        assert_eq!(
            sql,
            concat!(
                r#"UPDATE "snap_5"."t" SET "c" = "staged"."c", "v" = "t"."v" + "staged"."v" "#,
                r#"FROM (SELECT "k", "c", "v" FROM "rows" WHERE "v" > $1 OFFSET $2) AS "staged" "#,
                r#"WHERE "t"."k" = "staged"."k" AND (("t"."c", "t"."v") IS DISTINCT FROM ("staged"."c", "t"."v" + "staged"."v"))"#
            )
        );
    }

    /// The staged rows are a common table expression PostgreSQL folds into
    /// the deletion, fenced, and the deletion equates every key column with
    /// the staged column of its name through its `USING` list and tests the
    /// member column against the key set the staged row gives.
    #[test]
    fn a_key_set_delete_matches_the_folded_staged_rows_by_the_key_and_the_set() {
        let target_alias = Alias::new("doomed").into_iden();
        let staged = staged();
        let key_set = staged.column(Alias::new("v"));
        let delete = staged.key_set_delete(target(), &target_alias, &names(&["k"]), &Alias::new("c").into_iden(), key_set);
        let mut with = WithClause::new();
        with.cte(staged.common_table())
            .cte(CommonTableExpression::new().table_name(Alias::new("gone")).query(delete).to_owned());
        let (sql, values) = DeleteUsing::new(with.query(Query::select().expr(Expr::val(1)).take()))
            .using(target_alias, [Alias::new("staged").into_iden()])
            .rendered()
            .into_sql_and_values();
        assert_eq!(
            sql,
            concat!(
                r#"WITH "staged" AS NOT MATERIALIZED (SELECT "k", "c", "v" FROM "rows" WHERE "v" > $1 OFFSET 0) , "#,
                r#""gone" AS (DELETE FROM "snap_5"."t" AS "doomed" USING "staged" WHERE "doomed"."k" = "staged"."k" AND "doomed"."c" = ANY("staged"."v")) "#,
                r#"SELECT $2"#
            )
        );
        assert_eq!(values.len(), 2, "{sql}");
    }
}
