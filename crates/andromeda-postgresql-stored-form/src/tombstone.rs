//! The history rows that record a deletion.
//!
//! Clause 4.5.7 keeps a deleted attribute in its temporal evolution as an
//! instance with no value, recorded at the instant of the deletion: an
//! `attribute_history` row whose value kind is the tombstone, and a queued
//! entry of the tombstone kind until the queue is applied. The end of a Scope
//! (clause 4.18) is a queued Scope entry whose value kind is the tombstone and
//! which names no path. Such an instance is
//! never a target value of a `q` or a geo-query, never aggregated and never
//! carries a value shape, and every statement that tells it apart says so
//! here, so no two statements can disagree on what a deletion is. The codes
//! are the broker's own constants, so they render inline and shift no
//! placeholder of the statement they join.

use andromeda_postgresql_schema::{temporal::AttributeHistory, temporal_intent::TemporalEntry};
use andromeda_postgresql_seaquery::literal::int_literal;
use andromeda_postgresql_stored_values::{scope_value_kind::ScopeValueKind, temporal_entry_kind::TemporalEntryKind, value_kind::ValueKind};
use sea_query::{Expr, ExprTrait, IntoIden, SimpleExpr};

/// Whether the attribute history row under `row` carries a value, which is
/// whether it is not a tombstone.
#[must_use]
pub fn carries_a_value(row: impl IntoIden) -> SimpleExpr {
    Expr::col((row.into_iden(), AttributeHistory::ValueKind)).ne(int_literal(i64::from(ValueKind::Tombstone.code())))
}

/// Whether the queued entry under `entry` is no tombstone, so no end of an
/// attribute instance a Core write deleted.
#[must_use]
pub fn entry_carries_a_value(entry: impl IntoIden) -> SimpleExpr {
    Expr::col((entry.into_iden(), TemporalEntry::EntryKind)).ne(int_literal(i64::from(TemporalEntryKind::Tombstone.code())))
}

/// Whether the queued entry under `entry` is the end of the Scope: a Scope
/// event that names no path.
#[must_use]
pub fn entry_ends_the_scope(entry: impl IntoIden) -> SimpleExpr {
    let entry = entry.into_iden();
    let is = |column: TemporalEntry, code: i16| Expr::col((entry.clone(), column)).eq(int_literal(i64::from(code)));
    is(TemporalEntry::EntryKind, TemporalEntryKind::Scope.code()).and(is(TemporalEntry::ValueKind, ScopeValueKind::Tombstone.code()))
}

#[cfg(test)]
mod tests {
    use crate::tombstone::{carries_a_value, entry_carries_a_value, entry_ends_the_scope};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Query};

    #[test]
    fn a_history_row_carries_a_value_unless_its_value_kind_is_the_tombstone() {
        let statement = Query::select().and_where(carries_a_value(Alias::new("ah"))).to_owned();
        assert_statement_snapshot!("tombstone-a-history-row-carries-a-value-unless-its-value-kind-is-the-tombstone", statement);
    }

    #[test]
    fn a_queued_entry_carries_a_value_unless_its_kind_is_the_tombstone() {
        let statement = Query::select().and_where(entry_carries_a_value(Alias::new("pe"))).to_owned();
        assert_statement_snapshot!("tombstone-a-queued-entry-carries-a-value-unless-its-kind-is-the-tombstone", statement);
    }

    #[test]
    fn a_queued_scope_event_without_a_path_ends_the_scope() {
        let statement = Query::select().and_where(entry_ends_the_scope(Alias::new("pe"))).to_owned();
        assert_statement_snapshot!("tombstone-a-queued-scope-event-without-a-path-ends-the-scope", statement);
    }
}
