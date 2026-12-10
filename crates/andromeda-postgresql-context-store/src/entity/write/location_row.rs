//! The writes of the location row, `entity_location`, that the entity
//! set-writes make beside the search row.
//!
//! A create of a located Entity inserts its row. An update writes the row only
//! where the hoisted `location`, its reach, its written form, its expiry or
//! the Entity's types differ from what the row holds: a stored row is updated
//! in place, and an Entity given its first `location` gets a row inserted,
//! both in the update statement, neither through `ON CONFLICT`. An Entity
//! losing its `location` keeps its row with NULL location columns, so the
//! spatial index catch-up, which reads the rows written since its previous
//! read, finds that the Entity left. Every write of the row stamps the writing
//! transaction in `written_xid`, the insert through the column's default.
//!
//! The update reads the row in the statement's snapshot. The anchor writes an
//! Entity only under the version its write was computed against, and every
//! writer of the location row moves that version under the same row lock, so
//! an Entity whose row another writer changed after the snapshot was taken is
//! refused before either write here reads it.

use crate::{
    entity::write::{
        staging::{HOISTED_LOCATION, from_inserted, projected},
        statement_ctes::{Ents, Ins, Proj},
    },
    error::ContextStoreError,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_schema::current::{Entities, EntityLocation};
use andromeda_postgresql_seaquery::{literal::int_literal, pg_operator::PgBinaryOperator, transaction_id::current_transaction_id};
use sea_query::{CaseStatement, Cond, DeleteStatement, Expr, ExprTrait, Iden, InsertStatement, JoinType, Query, SelectStatement, SimpleExpr, UpdateStatement};

/// A stored location row a first `location` is tested against, `held`.
#[derive(Iden, Clone, Copy)]
#[iden = "held"]
struct Held;

/// The columns a write of the location row sets from the projection, in the
/// order an insert lists them after the key.
const PROJECTED_COLUMNS: [EntityLocation; 5] = [
    EntityLocation::EntityTypeNameKeys,
    EntityLocation::LocationExpiresAt,
    EntityLocation::Location,
    EntityLocation::LocationReach,
    EntityLocation::LocationWritten,
];

/// `INSERT INTO entity_location (entity_key, entity_type_name_keys, location_expires_at, location, location_reach, location_written) <rows>`.
fn insert_of(target: &ContextTarget, rows: SelectStatement) -> Result<InsertStatement, ContextStoreError> {
    let mut insert = Query::insert();
    insert
        .into_table(table_of(target, EntityLocation::Table))
        .columns([EntityLocation::EntityKey].into_iter().chain(PROJECTED_COLUMNS))
        .select_from(rows)?;
    Ok(insert)
}

/// `rows` projecting the key `key` and the projected columns.
fn projecting(mut rows: SelectStatement, key: SimpleExpr) -> SelectStatement {
    rows.expr(key);
    for column in PROJECTED_COLUMNS {
        rows.expr(projected(column));
    }
    rows.and_where(projected(HOISTED_LOCATION.stored).is_not_null());
    rows
}

/// The location row of every located Entity a create landed:
/// `INSERT INTO entity_location (entity_key, …) SELECT ins.entity_key, proj.entity_type_name_keys, …
/// FROM ins JOIN proj ON proj.id = ins.id WHERE proj.location IS NOT NULL`.
///
/// A create reaches an identity row with no current state, which holds no
/// location row: a core deletion removes it with the current state.
///
/// # Errors
///
/// Returns [`ContextStoreError::StatementBuild`] if the selection ever stops
/// matching the column list, which the fixed shape makes unreachable.
pub(super) fn inserted_location(target: &ContextTarget) -> Result<InsertStatement, ContextStoreError> {
    insert_of(target, projecting(from_inserted(), Expr::col((Ins, Entities::EntityKey))))
}

/// The location row of every Entity the update anchor landed that gains its
/// first `location`:
/// `INSERT INTO entity_location (entity_key, …) SELECT ents.entity_key, proj.entity_type_name_keys, …
/// FROM ents JOIN proj ON proj.id = ents.id
/// WHERE proj.location IS NOT NULL AND NOT proj.loc_kept
///   AND NOT EXISTS (SELECT 1 FROM entity_location AS held WHERE held.entity_key = ents.entity_key)`.
///
/// # Errors
///
/// Returns [`ContextStoreError::StatementBuild`] if the selection ever stops
/// matching the column list, which the fixed shape makes unreachable.
pub(super) fn first_location(target: &ContextTarget) -> Result<InsertStatement, ContextStoreError> {
    let held = Query::select()
        .expr(int_literal(1))
        .from_as(table_of(target, EntityLocation::Table), Held)
        .and_where(Expr::col((Held, EntityLocation::EntityKey)).equals((Ents, Entities::EntityKey)))
        .take();
    let mut rows = projecting(
        Query::select()
            .from(Ents)
            .join(JoinType::Join, Proj, Expr::col((Proj, Entities::Id)).equals((Ents, Entities::Id)))
            .take(),
        Expr::col((Ents, Entities::EntityKey)),
    );
    rows.and_where(projected(HOISTED_LOCATION.kept).not()).and_where(Expr::exists(held).not());
    insert_of(target, rows)
}

/// The rewrite of the location row of each Entity the update anchor landed:
/// every projected column written where any of them differs from what is
/// stored, the geometry and its reach kept where the write keeps them, and the
/// row stamped with the writing transaction:
/// `UPDATE entity_location SET entity_type_name_keys = proj.entity_type_name_keys, location_expires_at = proj.location_expires_at,
/// location = CASE WHEN proj.loc_kept THEN entity_location.location ELSE proj.location END, …, written_xid = pg_current_xact_id()
/// FROM ents, proj WHERE proj.id = ents.id AND entity_location.entity_key = ents.entity_key
///   AND (entity_location.entity_type_name_keys IS DISTINCT FROM proj.entity_type_name_keys OR … )`.
///
/// The types are a copy of the search row's, so a type change of a located
/// Entity rewrites them and restamps the row, and the catch-up reads the
/// Entity under its new types.
pub(super) fn relocated(target: &ContextTarget) -> UpdateStatement {
    let stored = |column: EntityLocation| Expr::col((EntityLocation::Table, column));
    let differs = |column: EntityLocation| SimpleExpr::from(stored(column)).distinct_from(projected(column));
    let kept_or_projected = |column: EntityLocation| -> SimpleExpr {
        CaseStatement::new()
            .case(projected(HOISTED_LOCATION.kept), stored(column))
            .finally(projected(column))
            .into()
    };
    // Two written geometries can repair to the same stored one and still bow
    // differently or read back differently, so the reach and the written form
    // are compared on their own.
    let geometry_changed = Cond::all().add(projected(HOISTED_LOCATION.kept).not()).add(
        Cond::any()
            .add(differs(HOISTED_LOCATION.stored))
            .add(differs(HOISTED_LOCATION.reach_stored))
            .add(differs(HOISTED_LOCATION.written_stored)),
    );
    let mut update = Query::update();
    update
        .table(table_of(target, EntityLocation::Table))
        .value(EntityLocation::EntityTypeNameKeys, projected(EntityLocation::EntityTypeNameKeys))
        .value(EntityLocation::LocationExpiresAt, projected(EntityLocation::LocationExpiresAt))
        .value(HOISTED_LOCATION.stored, kept_or_projected(HOISTED_LOCATION.stored))
        .value(HOISTED_LOCATION.reach_stored, kept_or_projected(HOISTED_LOCATION.reach_stored))
        .value(HOISTED_LOCATION.written_stored, kept_or_projected(HOISTED_LOCATION.written_stored))
        .value(EntityLocation::WrittenXid, current_transaction_id())
        .from(Ents)
        .from(Proj)
        .cond_where(
            Cond::all()
                .add(Expr::col((Proj, Entities::Id)).equals((Ents, Entities::Id)))
                .add(stored(EntityLocation::EntityKey).equals((Ents, Entities::EntityKey)))
                .add(
                    Cond::any()
                        .add(differs(EntityLocation::EntityTypeNameKeys))
                        .add(differs(EntityLocation::LocationExpiresAt))
                        .add(geometry_changed),
                ),
        );
    update
}

/// The location rows of the Entities `keys` selects, deleted:
/// `DELETE FROM entity_location WHERE entity_key IN (<keys>)`.
pub(super) fn removed_locations(target: &ContextTarget, keys: SelectStatement) -> DeleteStatement {
    Query::delete()
        .from_table(table_of(target, EntityLocation::Table))
        .and_where(Expr::col(EntityLocation::EntityKey).in_subquery(keys))
        .take()
}

#[cfg(test)]
mod tests {
    use crate::entity::write::location_row::{first_location, inserted_location, relocated, removed_locations};
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Query};

    /// A create writes the location row of a located Entity alone.
    #[test]
    fn a_create_writes_the_location_row_of_a_located_entity() {
        assert_statement_snapshot!(
            "location-row-a-create-writes-the-location-row-of-a-located-entity",
            inserted_location(&ContextTarget::Live).expect("the insert builds")
        );
    }

    /// An Entity given its first `location` gets its row inserted where none
    /// is held, with no conflict clause.
    #[test]
    fn a_first_location_inserts_the_row_where_none_is_held() {
        assert_statement_snapshot!(
            "location-row-a-first-location-inserts-the-row-where-none-is-held",
            first_location(&ContextTarget::Live).expect("the insert builds")
        );
    }

    /// A geometry the write keeps is the stored column itself and is not
    /// compared; the types and the expiry are compared, and every rewrite is
    /// stamped with the writing transaction, which is itself not compared.
    #[test]
    fn a_moved_location_rewrites_the_row_where_a_projected_column_differs_and_stamps_it() {
        assert_statement_snapshot!(
            "location-row-a-moved-location-rewrites-the-row-where-a-projected-column-differs-and-stamps-it",
            relocated(&ContextTarget::Live)
        );
    }

    #[test]
    fn a_removed_location_row_is_deleted_by_key() {
        let keys = Query::select().column(Alias::new("entity_key")).from(Alias::new("doomed")).take();
        assert_statement_snapshot!(
            "location-row-a-removed-location-row-is-deleted-by-key",
            removed_locations(&ContextTarget::Live, keys)
        );
    }

    #[test]
    fn a_snapshot_writes_its_own_location_rows() {
        let key = SnapshotKey::try_from(5).expect("positive key");
        let snapshot = ContextTarget::Snapshot(SnapshotTarget::staging(key, "urn:ngsi-ld:Snapshot:s".parse().expect("valid snapshot uri")));
        assert_statement_snapshot!("location-row-a-snapshot-writes-its-own-location-rows", relocated(&snapshot));
    }
}
