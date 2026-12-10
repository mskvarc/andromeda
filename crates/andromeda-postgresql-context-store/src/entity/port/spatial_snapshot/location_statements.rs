//! The statements a location read runs, and how each reaches the store.
//!
//! A read of every location seeds or rebuilds a tenant's index, and an
//! unbounded change read takes in a backlog. Both take as long as what they
//! read is large and no request waits for either, so each runs in a
//! transaction of its own that lifts the statement timeout, and the planner may
//! give it parallel workers.
//!
//! A bounded change read runs before a geo query, as one statement planned
//! once per session without its values and run without parallel workers
//! ([`BOUNDED_CHANGE_PLANNING`]). On a session opened with that planning it
//! opens no transaction and is planned once, and it keeps the session's
//! statement timeout. Until a tenant's tables are analysed, the planner takes
//! the range above the horizon for a fixed share of the table, enough rows to
//! plan a worker whose start costs many times the read.
//!
//! A plan made without the horizon cannot estimate how many rows lie above
//! it, and a join method chosen on that estimate can read `entities` whole.
//! So each arm of the bounded read reads `entity_location` alone by its index
//! on `written_xid`, behind its row limit, and looks the identifier of each
//! row's Entity up by key. The lookup is per row, so the plan does not depend
//! on how many rows the planner expects. The location row carries the Entity's
//! types beside its `location`, so no other relation is read.
//!
//! An Entity that lost its `location` keeps its location row, its location
//! columns NULL and its `written_xid` restamped, so a change read returns it
//! and the index drops it. A deletion removes the row, so no change read
//! returns the deleted Entity, which stays a candidate the store drops until
//! the next rebuild.

use andromeda_entity::{error::EntityError, port::spatial_snapshot::ChangeHorizon};
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
use andromeda_postgresql_schema::current::{Entities, EntityLocation};
use andromeda_postgresql_seaquery::{
    cast::{cast, typed_null},
    pg_array::any,
    pg_type::PostgresType,
    setting::Setting,
    statement_planning::StatementPlanning,
    transaction::{Isolation, TransactionStart},
    transaction_id::{as_position, as_transaction_id, as_transaction_ids, snapshot_in_progress_positions, snapshot_xmax},
};
use andromeda_postgresql_stored_form::names_in_key_order::type_names_of;
use sea_query::{Condition, Expr, ExprTrait, Iden, JoinType, Order, Query, QueryStatementBuilder, SelectStatement, SimpleExpr, UnionType};
use std::num::NonZeroUsize;

/// How a bounded change read is planned: once per session without its
/// values, since each arm takes one access path whatever horizon is bound, and
/// without parallel workers.
pub(super) const BOUNDED_CHANGE_PLANNING: StatementPlanning = StatementPlanning::GenericSerial;

/// The location rows written at or above the horizon's ceiling, `above`.
#[derive(Iden, Clone, Copy)]
#[iden = "above"]
struct Above;

/// The location rows the transactions in progress below the ceiling wrote,
/// `in_progress`.
#[derive(Iden, Clone, Copy)]
#[iden = "in_progress"]
struct InProgress;

/// A [`ChangeHorizon`] in the `bigint` form the statement binds it as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BoundHorizon {
    /// The previous read's `xmax`.
    ceiling: i64,
    /// The transactions in progress below it when the previous read was taken.
    unseen: Vec<i64>,
}

impl TryFrom<&ChangeHorizon> for BoundHorizon {
    type Error = EntityError;

    fn try_from(horizon: &ChangeHorizon) -> Result<BoundHorizon, EntityError> {
        let position = |position: u64| i64::try_from(position).map_err(|error| EntityError::from(PersistenceFailure::Unencodable.record(&error)));
        Ok(BoundHorizon {
            ceiling: position(horizon.ceiling())?,
            unseen: horizon.unseen().iter().copied().map(position).collect::<Result<_, _>>()?,
        })
    }
}

impl BoundHorizon {
    /// A location row written at or above the ceiling, which the index on
    /// `written_xid` reads as a range.
    fn at_or_above_ceiling(&self) -> SimpleExpr {
        written().gte(as_transaction_id(Expr::val(self.ceiling)))
    }

    /// A location row written by one of the transactions in progress below the
    /// ceiling, which the index on `written_xid` reads one probe each; `None`
    /// when none was in progress.
    fn by_unseen(&self) -> Option<SimpleExpr> {
        // clone: the statement owns every value it binds
        (!self.unseen.is_empty()).then(|| written().eq(any(as_transaction_ids(Expr::val(self.unseen.clone())))))
    }
}

/// Which entities a location read in a transaction of its own returns.
#[derive(Clone, Copy, Debug)]
pub(super) enum LocationFilter<'h> {
    /// Every entity that conveys a `location`.
    Located,
    /// Every entity whose location row was written above this horizon and below
    /// the `xmax` of the read's snapshot, located or not, since an entity that
    /// lost its `location` has to leave the index.
    ChangedSince(&'h BoundHorizon),
}

/// The transaction a full read and an unbounded change read run in: it lifts
/// the statement timeout and leaves parallel workers to the planner.
pub(super) fn read_transaction() -> TransactionStart {
    TransactionStart::at(Isolation::ReadCommitted).with_local(Setting::StatementTimeout, "0")
}

/// The horizon of the statement's snapshot, then one row per entity the filter
/// selects: its identifier, its type IRIs (read back through the type
/// dictionary) and its `location` as EWKB.
///
/// The two are one `UNION ALL` so they share the statement's one snapshot, and
/// the horizon row comes back even when no entity does.
pub(super) fn locations_statement(filter: LocationFilter<'_>) -> SelectStatement {
    let mut entities = entity_row(EntityLocation::Table, Expr::col((Entities::Table, Entities::Id)));
    entities.from(Entities::Table).join(
        JoinType::Join,
        EntityLocation::Table,
        Expr::col((EntityLocation::Table, EntityLocation::EntityKey)).equals((Entities::Table, Entities::EntityKey)),
    );
    match filter {
        LocationFilter::Located => {
            entities.and_where(Expr::col((EntityLocation::Table, EntityLocation::Location)).is_not_null());
        }
        LocationFilter::ChangedSince(horizon) => {
            entities
                .cond_where(Condition::any().add(horizon.at_or_above_ceiling()).add_option(horizon.by_unseen()))
                .and_where(below_snapshot_xmax());
        }
    }
    let mut statement = horizon_row();
    statement.union(UnionType::All, entities.take());
    statement
}

/// The horizon of the statement's snapshot, then one row per entity whose
/// location row was written above `horizon` and below the `xmax` of the
/// statement's snapshot, located or not, as [`locations_statement`] returns
/// them.
///
/// The entity rows come in two arms of at most `at_most` + 1 rows each: the
/// rows written at or above the ceiling, oldest first, and the rows the
/// transactions in progress below it wrote, an arm of its own because a batch
/// one of them committed since may be large. A transaction in progress lies
/// below the ceiling, so the arms are disjoint, and more than `at_most` entity
/// rows in all means more entities changed than the read takes. An empty
/// `unseen` list reads no second arm.
pub(super) fn bounded_changes_statement(horizon: &BoundHorizon, at_most: NonZeroUsize) -> SelectStatement {
    let limit = u64::try_from(at_most.get()).map_or(u64::MAX, |at_most| at_most.saturating_add(1));
    let mut above = changed_rows(horizon.at_or_above_ceiling(), limit);
    above.order_by((EntityLocation::Table, EntityLocation::WrittenXid), Order::Asc);
    let mut statement = horizon_row();
    statement.union(UnionType::All, entity_rows_of(above, Above));
    if let Some(by_unseen) = horizon.by_unseen() {
        statement.union(UnionType::All, entity_rows_of(changed_rows(by_unseen, limit), InProgress));
    }
    statement
}

/// The row carrying the `xmax` of the statement's snapshot and the
/// transactions in progress below it, its entity columns null.
fn horizon_row() -> SelectStatement {
    Query::select()
        .expr(as_position(snapshot_xmax()))
        .expr(snapshot_in_progress_positions())
        .expr(typed_null(PostgresType::Text))
        .expr(typed_null(PostgresType::TextArray))
        .expr(typed_null(PostgresType::Bytea))
        .take()
}

/// The columns of an entity row whose location row `source` names: the
/// horizon columns null, `identifier`, the type IRIs read back through the type
/// dictionary and the `location` as EWKB.
fn entity_row(source: impl Iden + Copy, identifier: SimpleExpr) -> SelectStatement {
    Query::select()
        .expr(typed_null(PostgresType::Bigint))
        .expr(typed_null(PostgresType::BigintArray))
        .expr(identifier)
        .expr(type_names_of(Expr::col((source, EntityLocation::EntityTypeNameKeys))))
        .expr(cast(Expr::col((source, EntityLocation::Location)), PostgresType::Bytea))
        .take()
}

/// An entity row per location row of `changed`, read behind its row limit as
/// `alias`, each with its Entity's identifier looked up by key.
///
/// The lookup is a scalar subquery in the select list, so the planner has no
/// join method to choose and the plan is the same whatever number of rows it
/// expects. Every location row has its Entity in the same snapshot, since
/// `entity_location` references `entities` with `ON DELETE CASCADE`.
fn entity_rows_of(changed: SelectStatement, alias: impl Iden + Copy) -> SelectStatement {
    let mut rows = entity_row(alias, identifier_by_key(alias));
    rows.from_subquery(changed, alias);
    rows
}

/// `(SELECT entities.id FROM entities WHERE entities.entity_key = <source>.entity_key)`,
/// the identifier of the Entity of the location row `source` names.
fn identifier_by_key(source: impl Iden + Copy) -> SimpleExpr {
    let mut identifier = Query::select();
    identifier
        .column((Entities::Table, Entities::Id))
        .from(Entities::Table)
        .and_where(Expr::col((Entities::Table, Entities::EntityKey)).equals((source, EntityLocation::EntityKey)));
    SimpleExpr::SubQuery(None, Box::new(identifier.into_sub_query_statement()))
}

/// The key, type keys and `location` of the location rows `changed` selects
/// below the `xmax` of the statement's snapshot, at most `limit` of them.
///
/// PostgreSQL neither merges a subquery under a `LIMIT` into the statement
/// around it nor pushes a condition of that statement into it, so the read is
/// planned on its own.
fn changed_rows(changed: SimpleExpr, limit: u64) -> SelectStatement {
    Query::select()
        .columns([EntityLocation::EntityKey, EntityLocation::EntityTypeNameKeys, EntityLocation::Location].map(|column| (EntityLocation::Table, column)))
        .from(EntityLocation::Table)
        .and_where(changed)
        .and_where(below_snapshot_xmax())
        .limit(limit)
        .take()
}

/// The `written_xid` of a location row.
fn written() -> SimpleExpr {
    Expr::col((EntityLocation::Table, EntityLocation::WrittenXid))
}

/// A location row written below the `xmax` of the statement's snapshot.
fn below_snapshot_xmax() -> SimpleExpr {
    written().lt(snapshot_xmax())
}

#[cfg(test)]
mod tests {
    use crate::entity::port::spatial_snapshot::location_statements::{
        BOUNDED_CHANGE_PLANNING,
        BoundHorizon,
        LocationFilter,
        bounded_changes_statement,
        locations_statement,
        read_transaction,
    };
    use andromeda_entity::{error::EntityError, port::spatial_snapshot::ChangeHorizon, spatial_watermark::QUERY_CATCH_UP_BOUND};
    use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
    use andromeda_postgresql_pool::planned_sessions::PlannedSessions;
    use andromeda_postgresql_seaquery::{
        assert_statement_snapshot,
        setting::Setting,
        transaction::{Isolation, TransactionStart},
    };
    use pretty_assertions::assert_eq;
    use std::time::Duration;
    use url::Url;

    #[test]
    fn a_full_read_returns_the_snapshot_ceiling_and_in_progress_transactions_beside_every_located_entity() {
        assert_statement_snapshot!(
            "location-statements-a-full-read-returns-the-snapshot-ceiling-and-in-progress-transactions-beside-every-located-entity",
            locations_statement(LocationFilter::Located)
        );
    }

    #[test]
    fn an_unbounded_change_read_selects_above_the_ceiling_or_among_the_unseen() {
        let horizon = BoundHorizon {
            ceiling: 42,
            unseen: vec![17, 40],
        };
        assert_statement_snapshot!(
            "location-statements-an-unbounded-change-read-selects-above-the-ceiling-or-among-the-unseen",
            locations_statement(LocationFilter::ChangedSince(&horizon))
        );
    }

    #[test]
    fn an_unbounded_change_read_with_nothing_in_progress_selects_above_the_ceiling_alone() {
        let horizon = BoundHorizon {
            ceiling: 42,
            unseen: Vec::new(),
        };
        assert_statement_snapshot!(
            "location-statements-an-unbounded-change-read-with-nothing-in-progress-selects-above-the-ceiling-alone",
            locations_statement(LocationFilter::ChangedSince(&horizon))
        );
    }

    #[test]
    fn a_bounded_change_read_reads_each_arm_by_written_xid_behind_a_fence() {
        let horizon = BoundHorizon {
            ceiling: 42,
            unseen: vec![17, 40],
        };
        assert_statement_snapshot!(
            "location-statements-a-bounded-change-read-reads-each-arm-by-written-xid-behind-a-fence",
            bounded_changes_statement(&horizon, QUERY_CATCH_UP_BOUND)
        );
    }

    #[test]
    fn a_bounded_change_read_with_nothing_in_progress_reads_the_range_arm_alone() {
        let horizon = BoundHorizon {
            ceiling: 42,
            unseen: Vec::new(),
        };
        assert_statement_snapshot!(
            "location-statements-a-bounded-change-read-with-nothing-in-progress-reads-the-range-arm-alone",
            bounded_changes_statement(&horizon, QUERY_CATCH_UP_BOUND)
        );
    }

    #[tokio::test]
    async fn a_bounded_change_read_is_planned_generically_on_a_planned_session() {
        let sessions = PlannedSessions::generic_serial(
            &Url::parse("postgres://andromeda@unreachable.invalid:5432/tenant").expect("a connection URL"),
            1,
            Duration::from_millis(50),
        )
        .expect("a lazily opened pool");
        assert!(sessions.serves(BOUNDED_CHANGE_PLANNING));
    }

    #[test]
    fn a_full_read_and_an_unbounded_change_read_lift_the_statement_timeout_and_leave_parallel_workers_to_the_planner() {
        assert_eq!(
            read_transaction(),
            TransactionStart::at(Isolation::ReadCommitted).with_local(Setting::StatementTimeout, "0")
        );
    }

    #[test]
    fn a_horizon_beyond_the_signed_range_is_unencodable() {
        assert!(matches!(
            BoundHorizon::try_from(&ChangeHorizon::new(u64::MAX, Vec::new())),
            Err(EntityError::Persistence(PersistenceFailure::Unencodable))
        ));
    }
}
