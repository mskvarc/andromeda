//! How much of a table changed since its last vacuum, read live from the
//! cumulative statistics PostgreSQL keeps of it.
//!
//! Vacuum marks a heap page all-visible once every transaction sees each of
//! its rows, and an index-only scan skips the heap on such pages alone. An
//! insert, an update or a delete clears the mark of each page it writes until
//! the next vacuum sets it again. The statistics count the dead rows the
//! changes left (`n_dead_tup`) and the rows inserted since the last vacuum
//! (`n_ins_since_vacuum`) beside the live rows (`n_live_tup`), so their ratio
//! estimates how much of the table an index-only scan finds unmarked, and
//! does not bound it. A writing backend reports its counts when it goes idle,
//! up to about ten seconds after its writes, so counts reported after a
//! vacuum still count as changes since it. Pruning lowers the dead count
//! while the pages it prunes stay unmarked.

use crate::{cast::cast, identifier::quoted_table, pg_type::PostgresType};
use sea_query::{Expr, ExprTrait, Func, Iden, SimpleExpr, TableName};

/// The statistics functions of one table.
#[derive(Iden, Clone, Copy)]
enum TableStatistic {
    /// `pg_stat_get_dead_tuples`: the dead rows the table holds.
    #[iden = "pg_stat_get_dead_tuples"]
    DeadRows,
    /// `pg_stat_get_ins_since_vacuum`: the rows inserted since the last
    /// vacuum.
    #[iden = "pg_stat_get_ins_since_vacuum"]
    InsertedSinceVacuum,
    /// `pg_stat_get_live_tuples`: the live rows the table holds.
    #[iden = "pg_stat_get_live_tuples"]
    LiveRows,
}

/// `(pg_stat_get_dead_tuples(<t>) + pg_stat_get_ins_since_vacuum(<t>)) *
/// <live_per_change> <= pg_stat_get_live_tuples(<t>)`, `<t>` the relation
/// `table` names as a `regclass`: whether `table` changed at most one row
/// for every `live_per_change` of its live rows since its last vacuum.
///
/// The relation is bound as its quoted name, which the cast resolves by the
/// usual identifier rules, against the search path when it is unqualified. A
/// table the statistics hold no entry for counts no row of any kind, so it
/// holds.
#[must_use]
pub fn settled_since_vacuum(table: &TableName, live_per_change: u64) -> SimpleExpr {
    let statistic = |function: TableStatistic| -> SimpleExpr {
        let relation = cast(Expr::val(quoted_table(table)), PostgresType::Regclass);
        Func::cust(function).arg(relation).into()
    };
    statistic(TableStatistic::DeadRows)
        .add(statistic(TableStatistic::InsertedSinceVacuum))
        .mul(live_per_change)
        .lte(statistic(TableStatistic::LiveRows))
}

#[cfg(test)]
mod tests {
    use crate::changes_since_vacuum::settled_since_vacuum;
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, PostgresQueryBuilder, Query, TableName};

    #[test]
    fn the_changes_since_the_last_vacuum_are_weighed_against_the_live_rows() {
        let live = Query::select()
            .expr(settled_since_vacuum(&TableName::from(Alias::new("current_attributes")), 128))
            .to_owned();
        assert_eq!(
            live.to_string(PostgresQueryBuilder),
            r#"SELECT (pg_stat_get_dead_tuples('"current_attributes"'::regclass) + pg_stat_get_ins_since_vacuum('"current_attributes"'::regclass)) * 128 <= pg_stat_get_live_tuples('"current_attributes"'::regclass)"#
        );
    }

    #[test]
    fn a_snapshot_branch_names_its_own_table() {
        let branch = Query::select()
            .expr(settled_since_vacuum(
                &TableName::from((Alias::new("snap_7"), Alias::new("current_attributes"))),
                128,
            ))
            .to_owned();
        assert!(
            branch
                .to_string(PostgresQueryBuilder)
                .contains(r#"pg_stat_get_live_tuples('"snap_7"."current_attributes"'::regclass)"#)
        );
    }
}
