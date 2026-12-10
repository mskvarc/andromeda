//! The statements that write an Entity's `current_attributes` rows from the
//! `instances` and `grains` stagings, inside the statement that writes its
//! Entity row.
//!
//! Each reads an anchor: the common table expression holding the key and
//! identifier of every Entity row the statement wrote. Only the Entities the
//! anchor holds get rows, and a staged row or grain finds its Entity by
//! identifier. Every depth of an instance's sub-attribute tree travels inside
//! its row, so one statement writes an Entity of any nesting.
//!
//! An update touches only the rows its edit names
//! ([`RowEdit`](crate::current_attribute::row_edit::RowEdit)): the instances it
//! writes whole update their stored grain or are inserted, the rows that only
//! move take their new ordinal, and the grains it removes are deleted. The
//! sets are disjoint, so the statements run together without touching a row
//! twice. A move or a deletion tests the stored rows against its staged grains
//! as a hashed set, and a move reads each new ordinal from its grains
//! aggregated once, so neither joins the stored rows to the grains and neither
//! cost hangs on statistics that may still describe the table before a large
//! write.
//!
//! A stored grain an instance rewrites is updated through a probe of its
//! primary key, and a grain no row stores is inserted plainly: no
//! `ON CONFLICT` locks a row before updating it. Each Entity's rows are
//! written only once the anchor wrote its identity row, under the version the
//! write was computed against, and every writer of an Entity's rows moves that
//! version under the same row lock. A writer that committed after the
//! statement's snapshot was taken therefore makes the anchor refuse the
//! Entity, so the snapshot the probe and the insert read holds the Entity's
//! rows as they stand.

use crate::{
    current_attribute::{
        staged_grains::Grains,
        staging::{Instances, written_columns},
    },
    error::ContextStoreError,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_schema::current::{CurrentAttributes, Entities};
use andromeda_postgresql_seaquery::{
    boolean_test::boolean_test,
    fenced_relation::FencedRelation,
    keyed_lookup::{keyed_map, keyed_value},
    literal::int_literal,
    pg_array::any,
    pg_type::PostgresType,
    scalar_subquery::scalar_subquery,
};
use sea_query::{DeleteStatement, DynIden, Expr, ExprTrait, Iden, InsertStatement, IntoIden, JoinType, Query, SelectStatement, SimpleExpr, UpdateStatement};

/// The identifiers of the Entities whose edit stages a grain, `edited`.
#[derive(Iden, Clone, Copy)]
#[iden = "edited"]
struct Edited;

/// The staged rows an update writes whole, read behind its fence,
/// `restated`.
#[derive(Iden, Clone, Copy)]
#[iden = "restated"]
struct Restated;

/// A stored row a staged grain is tested against, `stored`.
#[derive(Iden, Clone, Copy)]
#[iden = "stored"]
struct Stored;

/// What an update does to the stored row of a grain it stages.
#[derive(Clone, Copy)]
enum GrainEdit {
    /// The row takes the ordinal the grain carries.
    Moved,
    /// The row is deleted; the grain carries no ordinal.
    Removed,
}

impl GrainEdit {
    /// The grains staged for this edit.
    fn staged(self) -> SimpleExpr {
        let ordinal = Expr::col((Grains, CurrentAttributes::Ordinal));
        match self {
            GrainEdit::Moved => ordinal.is_not_null(),
            GrainEdit::Removed => ordinal.is_null(),
        }
    }
}

/// The columns a stored row takes from the row an update writes in its place:
/// every written column but the grain it is matched by and `created_at`, which
/// the stored row keeps (clause 4.8).
fn rewritten_columns() -> impl Iterator<Item = CurrentAttributes> {
    written_columns().filter(|column| {
        !matches!(
            column,
            CurrentAttributes::AttributeNameKey | CurrentAttributes::DatasetKey | CurrentAttributes::CreatedAt
        )
    })
}

/// The grain columns a stored row and a staged row are matched by, the
/// primary key of `current_attributes`.
const GRAIN_COLUMNS: [CurrentAttributes; 3] = [CurrentAttributes::EntityKey, CurrentAttributes::AttributeNameKey, CurrentAttributes::DatasetKey];

/// The staged rows of every Entity `anchor` holds, each beside its Entity's
/// key, nothing filtered yet:
/// `SELECT anchor.entity_key, instances.… FROM anchor JOIN instances ON instances.id = anchor.id`.
fn staged_rows(anchor: &DynIden) -> SelectStatement {
    let mut select = Query::select();
    select.expr(Expr::col((anchor.clone(), Entities::EntityKey)));
    for column in written_columns() {
        select.expr(Expr::col((Instances, column)));
    }
    select.from(anchor.clone()).join(
        JoinType::Join,
        Instances,
        Expr::col((Instances, Entities::Id)).equals((anchor.clone(), Entities::Id)),
    );
    select
}

/// The rows of every Entity `anchor` holds, inserted:
/// `INSERT INTO current_attributes (entity_key, …) SELECT anchor.entity_key, instances.… FROM anchor JOIN instances ON instances.id = anchor.id`.
///
/// # Errors
///
/// Returns [`ContextStoreError::StatementBuild`] if the selection ever stops
/// matching the column list, which the shared column set makes unreachable.
pub(crate) fn inserted_rows(target: &ContextTarget, anchor: impl IntoIden) -> Result<InsertStatement, ContextStoreError> {
    insert_of(target, staged_rows(&anchor.into_iden()))
}

/// `INSERT INTO current_attributes (entity_key, …) <rows>`.
fn insert_of(target: &ContextTarget, rows: SelectStatement) -> Result<InsertStatement, ContextStoreError> {
    let mut columns = vec![CurrentAttributes::EntityKey];
    columns.extend(written_columns());
    let mut insert = Query::insert();
    insert
        .into_table(table_of(target, CurrentAttributes::Table))
        .columns(columns)
        .select_from(rows)?;
    Ok(insert)
}

/// The stored grains (clause 4.5.5) an update rewrites, for every Entity
/// `anchor` holds: each staged row's stored row updated in place with every
/// staged column but its grain and `created_at`, unless it already holds them:
/// `UPDATE current_attributes SET ordinal = restated.ordinal, …
/// FROM (SELECT anchor.entity_key, instances.… FROM anchor JOIN instances ON instances.id = anchor.id OFFSET 0) AS restated
/// WHERE current_attributes.entity_key = restated.entity_key AND … AND (current_attributes.ordinal, …) IS DISTINCT FROM (restated.ordinal, …)`.
///
/// The staged rows are fenced, so each reaches its stored row by one probe of
/// the primary key. `IS DISTINCT FROM` over row values compares field by field
/// with NULL counting as a value, each field by its type's own equality:
/// `numeric` ignores scale, jsonb is structural, and the `sub_attribute[]`
/// array compares element by element, each element field by field. A row an
/// update restates equal leaves no new heap or index tuple. A staged row whose
/// grain no row stores updates nothing; [`added_rows`] inserts it.
pub(crate) fn rewritten_rows(target: &ContextTarget, anchor: impl IntoIden) -> UpdateStatement {
    let grain = GRAIN_COLUMNS.map(IntoIden::into_iden);
    let rewritten = rewritten_columns().map(IntoIden::into_iden).collect::<Vec<_>>();
    FencedRelation::new(staged_rows(&anchor.into_iden()), Restated).probe_update(
        table_of(target, CurrentAttributes::Table),
        &CurrentAttributes::Table.into_iden(),
        &grain,
        &rewritten,
    )
}

/// The staged rows of every Entity `anchor` holds whose grain no row stores,
/// inserted:
/// `INSERT INTO current_attributes (entity_key, …) SELECT anchor.entity_key, instances.… FROM anchor JOIN instances ON instances.id = anchor.id
/// WHERE NOT EXISTS (SELECT 1 FROM current_attributes AS stored WHERE stored.entity_key = anchor.entity_key AND …)`.
///
/// # Errors
///
/// Returns [`ContextStoreError::StatementBuild`] if the selection ever stops
/// matching the column list, which the shared column set makes unreachable.
pub(crate) fn added_rows(target: &ContextTarget, anchor: impl IntoIden) -> Result<InsertStatement, ContextStoreError> {
    let anchor = anchor.into_iden();
    let staged = [
        Expr::col((anchor.clone(), Entities::EntityKey)),
        Expr::col((Instances, CurrentAttributes::AttributeNameKey)),
        Expr::col((Instances, CurrentAttributes::DatasetKey)),
    ];
    let mut probe = Query::select();
    probe.expr(int_literal(1)).from_as(table_of(target, CurrentAttributes::Table), Stored);
    for (column, staged) in GRAIN_COLUMNS.into_iter().zip(staged) {
        probe.and_where(Expr::col((Stored, column)).eq(staged));
    }
    let mut rows = staged_rows(&anchor);
    rows.and_where(Expr::exists(probe.take()).not());
    insert_of(target, rows)
}

/// The rows an update keeps as they are but at another written position, for
/// every Entity `anchor` holds:
/// `UPDATE current_attributes SET ordinal = ((SELECT jsonb_object_agg((anchor.entity_key, grains.attribute_name_key, grains.dataset_key)::text, grains.ordinal) FROM anchor JOIN grains ON grains.id = anchor.id WHERE grains.ordinal IS NOT NULL)
/// ->> (entity_key, attribute_name_key, dataset_key)::text)::integer
/// WHERE entity_key IN (<the Entities moving a grain>) AND ((<the row's grain>) IN (<the moved grains>)) IS TRUE`.
///
/// The moved rows are found as the removed ones are ([`dropped_rows`]), and
/// each reads its new ordinal from the moved grains aggregated once into an
/// object keyed by grain ([`keyed_value`]), so no join between the stored rows
/// and the grains is left for stale statistics to plan as a rescan.
pub(crate) fn moved_rows(target: &ContextTarget, anchor: impl IntoIden) -> UpdateStatement {
    let anchor = anchor.into_iden();
    let ordinals = scalar_subquery(
        edited_grains(&anchor, GrainEdit::Moved)
            .expr(keyed_map(staged_grain_parts(&anchor), Expr::col((Grains, CurrentAttributes::Ordinal))))
            .take(),
    );
    Query::update()
        .table(table_of(target, CurrentAttributes::Table))
        .value(CurrentAttributes::Ordinal, keyed_value(ordinals, stored_grain_parts(), PostgresType::Integer))
        .and_where(stored(CurrentAttributes::EntityKey).in_subquery(edited_entities(&anchor, GrainEdit::Moved)))
        .and_where(boolean_test(stored_grain().in_subquery(staged_grains(&anchor, GrainEdit::Moved))))
        .take()
}

/// The stored rows an update removes, for every Entity `anchor` holds:
/// `DELETE FROM current_attributes WHERE entity_key IN (SELECT anchor.entity_key FROM anchor JOIN (SELECT DISTINCT grains.id FROM grains WHERE grains.ordinal IS NULL) AS edited ON edited.id = anchor.id)
/// AND ((entity_key, attribute_name_key, dataset_key) IN (SELECT anchor.entity_key, grains.attribute_name_key, grains.dataset_key FROM anchor JOIN grains ON grains.id = anchor.id WHERE grains.ordinal IS NULL)) IS TRUE`.
///
/// Only the rows of an Entity that removes a grain are read, and each is
/// tested against the removed grains as a hashed set ([`boolean_test`]),
/// so the deletion costs the rows of those Entities plus the grains whatever
/// the planner believes about either: right after a large write the statistics
/// of `current_attributes` can still read one row over pages that hold tens of
/// thousands. No member of either grain is NULL.
pub(crate) fn dropped_rows(target: &ContextTarget, anchor: impl IntoIden) -> DeleteStatement {
    let anchor = anchor.into_iden();
    Query::delete()
        .from_table(table_of(target, CurrentAttributes::Table))
        .and_where(stored(CurrentAttributes::EntityKey).in_subquery(edited_entities(&anchor, GrainEdit::Removed)))
        .and_where(boolean_test(stored_grain().in_subquery(staged_grains(&anchor, GrainEdit::Removed))))
        .take()
}

/// The keys of the Entities `anchor` holds that stage a grain for `edit`:
/// `SELECT anchor.entity_key FROM anchor JOIN (SELECT DISTINCT grains.id FROM grains WHERE <edit>) AS edited ON edited.id = anchor.id`.
fn edited_entities(anchor: &DynIden, edit: GrainEdit) -> SelectStatement {
    let edited = Query::select()
        .distinct()
        .column((Grains, Entities::Id))
        .from(Grains)
        .and_where(edit.staged())
        .take();
    Query::select()
        .column((anchor.clone(), Entities::EntityKey))
        .from(anchor.clone())
        .join_subquery(
            JoinType::Join,
            edited,
            Edited,
            Expr::col((Edited, Entities::Id)).equals((anchor.clone(), Entities::Id)),
        )
        .take()
}

/// The grains staged for `edit`, each as its primary key:
/// `SELECT anchor.entity_key, grains.attribute_name_key, grains.dataset_key FROM anchor JOIN grains ON grains.id = anchor.id WHERE <edit>`.
fn staged_grains(anchor: &DynIden, edit: GrainEdit) -> SelectStatement {
    edited_grains(anchor, edit).exprs(staged_grain_parts(anchor)).take()
}

/// The grains staged for `edit`, each paired with its Entity, with nothing
/// selected yet: `… FROM anchor JOIN grains ON grains.id = anchor.id WHERE <edit>`.
fn edited_grains(anchor: &DynIden, edit: GrainEdit) -> SelectStatement {
    Query::select()
        .from(anchor.clone())
        .join(JoinType::Join, Grains, Expr::col((Grains, Entities::Id)).equals((anchor.clone(), Entities::Id)))
        .and_where(edit.staged())
        .take()
}

/// A staged grain's primary key, its Entity's key from `anchor`:
/// `anchor.entity_key, grains.attribute_name_key, grains.dataset_key`.
fn staged_grain_parts(anchor: &DynIden) -> [SimpleExpr; 3] {
    [
        Expr::col((anchor.clone(), Entities::EntityKey)),
        Expr::col((Grains, CurrentAttributes::AttributeNameKey)),
        Expr::col((Grains, CurrentAttributes::DatasetKey)),
    ]
}

/// The stored rows of every Entity `anchor` holds whose identifier is in
/// `overwritten` and whose grain (clause 4.5.5) no staged row of that Entity
/// has:
/// `DELETE FROM current_attributes WHERE entity_key IN (SELECT entity_key FROM anchor WHERE id = ANY(<overwritten>))
/// AND (entity_key, attribute_name_key, dataset_key) NOT IN (SELECT anchor.entity_key, instances.attribute_name_key, instances.dataset_key FROM instances JOIN anchor ON anchor.id = instances.id)`.
///
/// The rows an update writes for an Entity it overwrites are every row that
/// Entity keeps, so a stored grain none of them has is one the written state
/// no longer holds. PostgreSQL never turns `NOT IN` into a join: each row of
/// the overwritten Entities is tested against the staged grains as a hashed
/// set, whatever the planner believes about either side. No member of either
/// grain is NULL, so `NOT IN` is the plain negation of membership.
pub(crate) fn vanished_rows(target: &ContextTarget, anchor: impl IntoIden, overwritten: SimpleExpr) -> DeleteStatement {
    let anchor = anchor.into_iden();
    let staged = Query::select()
        .column((anchor.clone(), Entities::EntityKey))
        .column((Instances, CurrentAttributes::AttributeNameKey))
        .column((Instances, CurrentAttributes::DatasetKey))
        .from(Instances)
        .join(
            JoinType::Join,
            anchor.clone(),
            Expr::col((anchor.clone(), Entities::Id)).equals((Instances, Entities::Id)),
        )
        .take();
    let overwriting = Query::select()
        .column(Entities::EntityKey)
        .from(anchor)
        .and_where(Expr::col(Entities::Id).eq(any(overwritten)))
        .take();
    Query::delete()
        .from_table(table_of(target, CurrentAttributes::Table))
        .and_where(stored(CurrentAttributes::EntityKey).in_subquery(overwriting))
        .and_where(stored_grain().not_in_subquery(staged))
        .take()
}

/// A stored row's grain, its primary key:
/// `(entity_key, attribute_name_key, dataset_key)`.
fn stored_grain() -> SimpleExpr {
    Expr::tuple(stored_grain_parts())
}

/// The parts of a stored row's grain: `entity_key, attribute_name_key, dataset_key`.
fn stored_grain_parts() -> [SimpleExpr; 3] {
    [
        stored(CurrentAttributes::EntityKey),
        stored(CurrentAttributes::AttributeNameKey),
        stored(CurrentAttributes::DatasetKey),
    ]
}

/// A stored row's column, `current_attributes.<column>`.
fn stored(column: CurrentAttributes) -> SimpleExpr {
    Expr::col((CurrentAttributes::Table, column))
}

#[cfg(test)]
mod tests {
    use crate::current_attribute::write::{added_rows, dropped_rows, inserted_rows, moved_rows, rewritten_rows, vanished_rows};
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Expr, PostgresQueryBuilder, SimpleExpr};

    fn anchor() -> Alias {
        Alias::new("ins")
    }

    /// The overwritten Entities as the one bound text array the update binds.
    fn overwritten() -> SimpleExpr {
        Expr::val(vec!["urn:ngsi-ld:Building:1".to_owned()])
    }

    /// Every row is inserted with its hoisted mark.
    #[test]
    fn the_insert_pairs_every_staged_row_with_its_entity_by_identifier() {
        assert_statement_snapshot!(
            "current-attribute-write-the-insert-pairs-every-staged-row-with-its-entity-by-identifier",
            inserted_rows(&ContextTarget::Live, anchor()).expect("the insert builds")
        );
    }

    /// Clause 4.8: a surviving grain is updated in place through one probe of
    /// its primary key and keeps the `createdAt` it was stored with; every
    /// other staged column, its new ordinal, its element array, its repaired
    /// geometry and its hoisted mark included, replaces the stored one, and a
    /// row restated equal is not rewritten.
    #[test]
    fn a_surviving_grain_is_updated_in_place_through_a_probe_of_its_key() {
        assert_statement_snapshot!(
            "current-attribute-write-a-surviving-grain-is-updated-in-place-through-a-probe-of-its-key",
            rewritten_rows(&ContextTarget::Live, anchor())
        );
    }

    /// A staged grain no row stores is inserted with no conflict clause, so
    /// no stored row is locked before it is written.
    #[test]
    fn a_grain_no_row_stores_is_inserted_without_a_conflict_clause() {
        assert_statement_snapshot!(
            "current-attribute-write-a-grain-no-row-stores-is-inserted-without-a-conflict-clause",
            added_rows(&ContextTarget::Live, anchor()).expect("the insert builds")
        );
    }

    /// A row that only moves takes its new ordinal and nothing else. Only the
    /// Entities that move a grain are read, their rows are picked by hashed
    /// membership, and each reads its ordinal from the moved grains aggregated
    /// once, so no join pairs the stored rows with the grains.
    #[test]
    fn a_moved_row_reads_its_new_ordinal_by_its_grain() {
        let sql = moved_rows(&ContextTarget::Live, anchor()).to_string(PostgresQueryBuilder);
        assert_eq!(
            sql,
            concat!(
                r#"UPDATE "current_attributes" SET "ordinal" = "#,
                r#"((SELECT jsonb_object_agg(("ins"."entity_key", "grains"."attribute_name_key", "grains"."dataset_key")::text, "grains"."ordinal") "#,
                r#"FROM "ins" JOIN "grains" ON "grains"."id" = "ins"."id" WHERE "grains"."ordinal" IS NOT NULL) "#,
                r#"->> (("current_attributes"."entity_key", "current_attributes"."attribute_name_key", "current_attributes"."dataset_key")::text))::integer "#,
                r#"WHERE "current_attributes"."entity_key" IN "#,
                r#"(SELECT "ins"."entity_key" FROM "ins" JOIN (SELECT DISTINCT "grains"."id" FROM "grains" WHERE "grains"."ordinal" IS NOT NULL) AS "edited" ON "edited"."id" = "ins"."id") "#,
                r#"AND ((("current_attributes"."entity_key", "current_attributes"."attribute_name_key", "current_attributes"."dataset_key") IN "#,
                r#"(SELECT "ins"."entity_key", "grains"."attribute_name_key", "grains"."dataset_key" FROM "ins" JOIN "grains" ON "grains"."id" = "ins"."id" WHERE "grains"."ordinal" IS NOT NULL)) IS TRUE)"#
            )
        );
    }

    /// Clause 4.5.5: deleting one dataset instance deletes the row of that
    /// grain. Only the Entities that remove a grain are read, and their rows
    /// are tested against the removed grains by membership wrapped in
    /// `IS TRUE`, which PostgreSQL hashes instead of joining.
    #[test]
    fn a_vanished_grain_is_deleted_by_hashed_membership() {
        let sql = dropped_rows(&ContextTarget::Live, anchor()).to_string(PostgresQueryBuilder);
        assert_eq!(
            sql,
            concat!(
                r#"DELETE FROM "current_attributes" WHERE "current_attributes"."entity_key" IN "#,
                r#"(SELECT "ins"."entity_key" FROM "ins" JOIN (SELECT DISTINCT "grains"."id" FROM "grains" WHERE "grains"."ordinal" IS NULL) AS "edited" ON "edited"."id" = "ins"."id") "#,
                r#"AND ((("current_attributes"."entity_key", "current_attributes"."attribute_name_key", "current_attributes"."dataset_key") IN "#,
                r#"(SELECT "ins"."entity_key", "grains"."attribute_name_key", "grains"."dataset_key" FROM "ins" JOIN "grains" ON "grains"."id" = "ins"."id" WHERE "grains"."ordinal" IS NULL)) IS TRUE)"#
            )
        );
    }

    /// An overwritten Entity's stored grain no staged row has is removed by
    /// its whole grain, for the overwritten Entities alone, through `NOT IN`,
    /// which PostgreSQL hashes instead of joining.
    #[test]
    fn a_grain_an_overwrite_does_not_restate_is_removed_by_hashed_membership() {
        let (sql, values) = vanished_rows(&ContextTarget::Live, anchor(), overwritten()).build(PostgresQueryBuilder);
        pretty_assertions::assert_eq!(values.0.len(), 1, "{sql}");
        assert_eq!(
            sql,
            concat!(
                r#"DELETE FROM "current_attributes" WHERE "current_attributes"."entity_key" IN (SELECT "entity_key" FROM "ins" WHERE "id" = ANY($1)) "#,
                r#"AND ("current_attributes"."entity_key", "current_attributes"."attribute_name_key", "current_attributes"."dataset_key") NOT IN "#,
                r#"(SELECT "ins"."entity_key", "instances"."attribute_name_key", "instances"."dataset_key" FROM "instances" JOIN "ins" ON "ins"."id" = "instances"."id")"#
            )
        );
    }

    #[test]
    fn the_rows_land_in_the_branch_schema() {
        use andromeda_context_space::{snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
        let key = SnapshotKey::try_from(5).expect("positive key");
        let target = ContextTarget::Snapshot(SnapshotTarget::staging(key, "urn:ngsi-ld:Snapshot:s".parse().expect("valid snapshot uri")));
        let insert = inserted_rows(&target, anchor()).expect("the insert builds").to_string(PostgresQueryBuilder);
        assert!(insert.contains(r#"INSERT INTO "snap_5_stg"."current_attributes""#), "{insert}");
        let moved = moved_rows(&target, anchor()).to_string(PostgresQueryBuilder);
        assert!(moved.contains(r#"UPDATE "snap_5_stg"."current_attributes""#), "{moved}");
        for delete in [
            dropped_rows(&target, anchor()).to_string(PostgresQueryBuilder),
            vanished_rows(&target, anchor(), overwritten()).to_string(PostgresQueryBuilder),
        ] {
            assert!(delete.contains(r#"DELETE FROM "snap_5_stg"."current_attributes""#), "{delete}");
        }
    }
}
