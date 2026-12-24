//! The statements that write an Entity's `current_attributes` rows from the
//! `instances`, `grains` and removal group stagings, inside the statement that
//! writes its Entity row.
//!
//! Each reads an anchor: the common table expression holding the key and
//! identifier of every Entity row the statement wrote. Only the Entities the
//! anchor holds get rows, and a staged row, grain or group finds its Entity by
//! identifier. Every depth of an instance's sub-attribute tree travels inside
//! its row, so one statement writes an Entity of any nesting.
//!
//! An update touches only the rows its edit names
//! ([`RowEdit`](crate::current_attribute::row_edit::RowEdit)): the instances it
//! writes whole update their stored grain or are inserted, the rows that only
//! move take their new ordinal, and the grains it removes are deleted. The
//! sets are disjoint, so the statements run together without touching a row
//! twice. A rewritten or moved row takes its absolute ordinal or its stored
//! one shifted, and an inserted row its absolute ordinal or the stored ordinal
//! of the kept row it follows plus its rank
//! ([`placed_ordinal`](crate::current_attribute::placed_ordinal)), so a
//! deletion moves no row. A rewrite and a move each read their staged rows or grains behind a
//! fence and reach each stored row through one probe of its primary key; a
//! deletion reads its (Entity, attribute) groups behind a fence and reaches
//! each group's rows through one index scan of its key set. Each costs the
//! rows it stages whatever the statistics of `current_attributes` say, even
//! when they still describe the table before a large write. The deletion of an
//! overwritten Entity's rows has no grain to probe for and tests every stored
//! row of that Entity as a hashed set.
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
        hoisted_grain::rewritten_hoisted_geometry,
        placed_ordinal::{added_ordinal, kept_ordinal},
        staged_grains::Grains,
        staged_removals::{KeyBound, RemovalArrays, removal_groups},
        staging::{HoistedKept, Instances, PlacementColumn, written_columns},
    },
    error::ContextStoreError,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_schema::current::{CurrentAttributes, Entities};
use andromeda_postgresql_seaquery::{
    cast::cast,
    delete_using::DeleteUsing,
    fenced_relation::FencedRelation,
    literal::int_literal,
    pg_array::{any, array_slice},
    pg_type::PostgresType,
};
use sea_query::{
    CommonTableExpression,
    DeleteStatement,
    DynIden,
    Expr,
    ExprTrait,
    Iden,
    InsertStatement,
    IntoIden,
    JoinType,
    Query,
    SelectStatement,
    SimpleExpr,
    UpdateStatement,
};

/// The removal groups of an update, read behind their fence, `removed`.
#[derive(Iden, Clone, Copy)]
#[iden = "removed"]
struct Removed;

/// The grains an update moves, read behind their fence, `reordered`.
#[derive(Iden, Clone, Copy)]
#[iden = "reordered"]
struct Reordered;

/// A stored row a removal group deletes, `doomed`.
///
/// Spelled nowhere else in a statement, so the single `AS "doomed"` the
/// deletion's target renders is the one [`with_dropped_using`] joins the
/// removal groups after.
#[derive(Iden, Clone, Copy)]
#[iden = "doomed"]
struct Doomed;

/// The staged rows an update writes whole, read behind its fence,
/// `restated`.
#[derive(Iden, Clone, Copy)]
#[iden = "restated"]
struct Restated;

/// A stored row a staged grain is tested against, `stored`.
#[derive(Iden, Clone, Copy)]
#[iden = "stored"]
struct Stored;

/// The columns a stored row of `target` takes from the row an update writes in its
/// place: every written column but the grain it is matched by and, in the live
/// context, `created_at`, which the stored row keeps (clause 4.8).
///
/// In a Snapshot the row written has the `createdAt` to store. A capture enters
/// nothing, so the instance that takes the place of another keeps the one its holder
/// answered (clause 5.16.1.4), and a client's write states the one of the instance it
/// modifies.
fn rewritten_columns(target: &ContextTarget) -> impl Iterator<Item = CurrentAttributes> {
    let created_at_stays = match target {
        ContextTarget::Live => true,
        ContextTarget::Snapshot(_) => false,
    };
    written_columns().filter(move |column| {
        let is_grain = matches!(column, CurrentAttributes::AttributeNameKey | CurrentAttributes::DatasetKey);
        let stays = created_at_stays && matches!(column, CurrentAttributes::CreatedAt);
        !is_grain && !stays
    })
}

/// The grain columns a stored row and a staged row are matched by, the
/// primary key of `current_attributes`.
const GRAIN_COLUMNS: [CurrentAttributes; 3] = [CurrentAttributes::EntityKey, CurrentAttributes::AttributeNameKey, CurrentAttributes::DatasetKey];

/// The staged rows of every Entity `anchor` holds, each beside its Entity's
/// key and with the expression `ordinal` builds in place of its staged
/// ordinal, nothing filtered yet:
/// `SELECT anchor.entity_key, instances.attribute_name_key, …, <ordinal>, … FROM anchor JOIN instances ON instances.id = anchor.id`.
fn staged_rows(anchor: &DynIden, ordinal: impl Fn() -> SimpleExpr) -> SelectStatement {
    let mut select = Query::select();
    select.expr(Expr::col((anchor.clone(), Entities::EntityKey)));
    for column in written_columns() {
        select.expr(if matches!(column, CurrentAttributes::Ordinal) {
            ordinal()
        } else {
            Expr::col((Instances, column))
        });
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
    insert_of(target, staged_rows(&anchor.into_iden(), staged_ordinal))
}

/// A staged row's own ordinal, `instances.ordinal`.
fn staged_ordinal() -> SimpleExpr {
    Expr::col((Instances, CurrentAttributes::Ordinal))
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
/// staged column but its grain and, in the live context, `created_at`
/// ([`rewritten_columns`]), its ordinal absolute or its stored one shifted and its `hoisted_geometry` kept where staged so, unless
/// it already holds them:
/// `UPDATE current_attributes SET ordinal = COALESCE(restated.ordinal, current_attributes.ordinal + restated.shift), …
/// FROM (SELECT anchor.entity_key, instances.…, instances.shift, instances.hoisted_kept FROM anchor JOIN instances ON instances.id = anchor.id OFFSET 0) AS restated
/// WHERE current_attributes.entity_key = restated.entity_key AND … AND (current_attributes.ordinal, …) IS DISTINCT FROM (COALESCE(…), …)`.
///
/// The staged rows are fenced, so each reaches its stored row by one probe of
/// the primary key. `IS DISTINCT FROM` over row values compares field by field
/// with NULL counting as a value, each field by its type's own equality:
/// `numeric` ignores scale, jsonb is structural, and the `sub_attribute[]`
/// array compares element by element, each element field by field. A row an
/// update restates equal leaves no new heap or index tuple. A staged row whose
/// grain no row stores updates nothing; [`added_rows`] inserts it.
pub(crate) fn rewritten_rows(target: &ContextTarget, anchor: impl IntoIden) -> UpdateStatement {
    let mut staged = staged_rows(&anchor.into_iden(), staged_ordinal);
    staged.expr(Expr::col((Instances, PlacementColumn::Shift)));
    staged.expr(Expr::col((Instances, HoistedKept)));
    let restated = FencedRelation::new(staged, Restated);
    let rewritten = rewritten_columns(target)
        .map(|column| {
            let value = if matches!(column, CurrentAttributes::Ordinal) {
                kept_ordinal(&restated)
            } else if matches!(column, CurrentAttributes::HoistedGeometry) {
                rewritten_hoisted_geometry(&restated)
            } else {
                restated.column(column)
            };
            (column.into_iden(), value)
        })
        .collect();
    restated.probe_update(
        table_of(target, CurrentAttributes::Table),
        &CurrentAttributes::Table.into_iden(),
        &GRAIN_COLUMNS.map(IntoIden::into_iden),
        rewritten,
    )
}

/// The staged rows of every Entity `anchor` holds whose grain no row stores,
/// inserted at their absolute ordinal or after the kept row they follow
/// ([`added_ordinal`]):
/// `INSERT INTO current_attributes (entity_key, …) SELECT anchor.entity_key, instances.…, <added ordinal>, … FROM anchor JOIN instances ON instances.id = anchor.id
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
    let mut rows = staged_rows(&anchor, || added_ordinal(target, &anchor));
    rows.and_where(Expr::exists(probe.take()).not());
    insert_of(target, rows)
}

/// The rows an update keeps as they are but at another ordinal, absolute or
/// their stored one shifted, for every Entity `anchor` holds:
/// `UPDATE current_attributes SET ordinal = COALESCE(reordered.ordinal, current_attributes.ordinal + reordered.shift)
/// FROM (SELECT anchor.entity_key, grains.attribute_name_key, grains.dataset_key, grains.ordinal, grains.shift FROM anchor JOIN grains ON grains.id = anchor.id OFFSET 0) AS reordered
/// WHERE current_attributes.entity_key = reordered.entity_key AND … AND (current_attributes.ordinal) IS DISTINCT FROM (COALESCE(…))`.
///
/// The fence keeps the moved grains a relation of their own, so PostgreSQL
/// reaches each stored row through `pk_ca_grain` by its full key, one probe
/// per moved grain, whatever the statistics of either side say, and the move
/// costs the grains it moves however many rows their Entities hold. `grains`
/// holds moved grains alone. A shifted grain always changes its ordinal; a
/// grain restaged at its absolute position keeps a row already there, which
/// the `IS DISTINCT FROM` guard leaves unwritten.
pub(crate) fn moved_rows(target: &ContextTarget, anchor: impl IntoIden) -> UpdateStatement {
    let anchor = anchor.into_iden();
    let moved = Query::select()
        .expr(Expr::col((anchor.clone(), Entities::EntityKey)))
        .column((Grains, CurrentAttributes::AttributeNameKey))
        .column((Grains, CurrentAttributes::DatasetKey))
        .column((Grains, CurrentAttributes::Ordinal))
        .column((Grains, PlacementColumn::Shift))
        .from(anchor.clone())
        .join(JoinType::Join, Grains, Expr::col((Grains, Entities::Id)).equals((anchor, Entities::Id)))
        .take();
    let reordered = FencedRelation::new(moved, Reordered);
    let ordinal = kept_ordinal(&reordered);
    reordered.probe_update(
        table_of(target, CurrentAttributes::Table),
        &CurrentAttributes::Table.into_iden(),
        &GRAIN_COLUMNS.map(IntoIden::into_iden),
        vec![(CurrentAttributes::Ordinal.into_iden(), ordinal)],
    )
}

/// The deletion of the stored rows an update removes, and the relation of
/// removal groups it joins.
pub(crate) struct DroppedRows {
    /// The removal groups of every Entity the anchor holds, each beside its
    /// Entity's key, as the common table expression the deletion joins:
    /// `removed AS NOT MATERIALIZED (SELECT anchor.entity_key, k.attribute_name_key, k.first_key, k.last_key
    /// FROM anchor JOIN UNNEST(<groups>) AS k(id, attribute_name_key, first_key, last_key) ON k.id = anchor.id OFFSET 0)`.
    pub(crate) removed: CommonTableExpression,
    /// The deletion, its `USING removed` spelled by [`with_dropped_using`]:
    /// `DELETE FROM current_attributes AS doomed WHERE doomed.entity_key = removed.entity_key AND …`.
    pub(crate) deletion: DeleteStatement,
}

/// The stored rows an update removes, for every Entity `anchor` holds, each
/// (Entity, attribute) group reading its dataset keys as the slice of the
/// staged `keys` its bounds give:
/// `DELETE FROM current_attributes AS doomed USING removed
/// WHERE doomed.entity_key = removed.entity_key AND doomed.attribute_name_key = removed.attribute_name_key
/// AND doomed.dataset_key = ANY(($keys::text[])[removed.first_key:removed.last_key])`.
///
/// PostgreSQL folds `removed` into the deletion as
/// `(SELECT … OFFSET 0) AS removed`, and the fence keeps the groups a relation
/// of their own, so each group is one scan of `pk_ca_grain` whose index
/// condition holds its whole key set, whatever the statistics of either side
/// say: right after a large write the statistics of `current_attributes` can
/// still read one row over pages that hold tens of thousands. The scan
/// descends once and walks the leaves across the sorted keys, so removing one
/// grain costs one descent and removing an Attribute's tail one range walk
/// over it, however many rows the Entity holds. The comparison follows the
/// column's `collate "C"`, the order the keys are staged in.
pub(crate) fn dropped_rows(target: &ContextTarget, anchor: impl IntoIden, staged: RemovalArrays) -> DroppedRows {
    let RemovalArrays { groups, keys } = staged;
    let removed = FencedRelation::new(removal_groups(&anchor.into_iden(), groups), Removed);
    let key_set = array_slice(cast(keys, PostgresType::TextArray), &Removed, &KeyBound::FirstKey, &KeyBound::LastKey);
    let deletion = removed.key_set_delete(
        table_of(target, CurrentAttributes::Table),
        &Doomed.into_iden(),
        &[CurrentAttributes::EntityKey.into_iden(), CurrentAttributes::AttributeNameKey.into_iden()],
        &CurrentAttributes::DatasetKey.into_iden(),
        key_set,
    );
    DroppedRows {
        removed: removed.common_table(),
        deletion,
    }
}

/// `statement`, the deletion of [`dropped_rows`] joining the removal groups:
/// `DELETE FROM current_attributes AS doomed USING removed …`.
pub(crate) fn with_dropped_using<S>(statement: S) -> DeleteUsing<S> {
    DeleteUsing::new(statement).using(Doomed, [Removed.into_iden()])
}

/// The stored rows of every Entity `anchor` holds whose identifier is in
/// `overwritten` and whose grain (clause 4.5.5) no staged row of that Entity
/// has:
/// `DELETE FROM current_attributes WHERE entity_key IN (SELECT entity_key FROM anchor WHERE id = ANY(<overwritten>))
/// AND (entity_key, attribute_name_key, dataset_key) NOT IN (SELECT anchor.entity_key, instances.attribute_name_key, instances.dataset_key FROM instances JOIN anchor ON anchor.id = instances.id)`.
///
/// The rows an update writes for an Entity it overwrites are every row that
/// Entity keeps, so a stored grain none of them has is one the written state
/// does not hold. No staged instance names the rows it removes, so every
/// stored row of an overwritten Entity is a candidate and there is no grain to
/// probe for. PostgreSQL never turns `NOT IN` into a join: each row of the
/// overwritten Entities is tested against the staged grains as a hashed set,
/// whatever the planner believes about either side. No member of either grain
/// is NULL, so `NOT IN` is the plain negation of membership.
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
    use crate::current_attribute::{
        staged_removals::{RemovalArrays, StagedRemovals, with_removals_alias},
        write::{DroppedRows, added_rows, dropped_rows, inserted_rows, moved_rows, rewritten_rows, vanished_rows, with_dropped_using},
    };
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_postgresql_seaquery::{
        assert_statement_snapshot,
        externally_bound::ExternallyBound,
        statement_arguments::StatementArguments,
        unnest::UnnestAliased,
    };
    use sea_query::{Alias, CommonTableExpression, Expr, PostgresQueryBuilder, Query, SimpleExpr, WithClause};

    fn anchor() -> Alias {
        Alias::new("ins")
    }

    /// The removal groups and dataset keys as the arrays the update binds,
    /// supplied to `arguments`.
    fn removals(arguments: &mut StatementArguments<'_>) -> RemovalArrays {
        StagedRemovals::default().into_slots(arguments).arrays()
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
    /// other staged column, its element array, its repaired geometry and its
    /// hoisted mark included, replaces the stored one, its ordinal the staged
    /// absolute one or its stored one plus the staged shift, its hoisted
    /// geometry the stored one where the staged row keeps it, and a row
    /// restated equal is not rewritten.
    #[test]
    fn a_surviving_grain_is_rewritten_at_its_absolute_or_shifted_ordinal_through_a_probe_of_its_key() {
        assert_statement_snapshot!(
            "current-attribute-write-a-surviving-grain-is-rewritten-at-its-absolute-or-shifted-ordinal-through-a-probe-of-its-key",
            rewritten_rows(&ContextTarget::Live, anchor())
        );
    }

    /// Clauses 4.8 and 5.16.1.4: retrieving an instance doesn't enter it, so one that
    /// takes the place of another in a Snapshot brings its own `createdAt`.
    #[test]
    fn a_surviving_grain_of_a_snapshot_takes_the_created_at_of_the_instance_written() {
        let key = SnapshotKey::try_from(5).expect("a positive key");
        let id = "urn:ngsi-ld:Snapshot:s".parse().expect("a valid identifier");
        assert_statement_snapshot!(
            "current-attribute-write-a-surviving-grain-of-a-snapshot-takes-the-created-at-of-the-instance-written",
            rewritten_rows(&ContextTarget::Snapshot(SnapshotTarget::staging(key, id)), anchor())
        );
    }

    /// A staged grain no row stores is inserted with no conflict clause, so
    /// no stored row is locked before it is written, at its absolute ordinal,
    /// or after the kept row it follows, whose stored ordinal one probe of its
    /// primary key reads.
    #[test]
    fn a_new_instance_is_inserted_after_the_kept_row_before_it_without_a_conflict_clause() {
        assert_statement_snapshot!(
            "current-attribute-write-a-new-instance-is-inserted-after-the-kept-row-before-it-without-a-conflict-clause",
            added_rows(&ContextTarget::Live, anchor()).expect("the insert builds")
        );
    }

    /// A row that only moves takes its staged absolute ordinal or its stored
    /// one plus the staged shift and nothing else, reached from its fenced
    /// moved grain through one probe of its primary key.
    #[test]
    fn a_moved_row_takes_its_absolute_or_shifted_ordinal_through_a_probe_of_its_key() {
        assert_statement_snapshot!(
            "current-attribute-write-a-moved-row-takes-its-absolute-or-shifted-ordinal-through-a-probe-of-its-key",
            moved_rows(&ContextTarget::Live, anchor())
        );
    }

    /// Clause 4.5.5: deleting dataset instances deletes the rows of those
    /// grains. Each (Entity, attribute) group is read from the staged groups
    /// joined to its Entity behind the fence, folded into the deletion and
    /// joined in `USING`, and reaches its rows by the Entity's and attribute's
    /// keys and its slice of the staged dataset keys.
    #[test]
    fn dropped_rows_delete_each_group_through_one_key_set() {
        let mut arguments = StatementArguments::default();
        let DroppedRows { removed, deletion } = dropped_rows(&ContextTarget::Live, anchor(), removals(&mut arguments));
        let mut with = WithClause::new();
        with.cte(removed)
            .cte(CommonTableExpression::new().table_name(Alias::new("dropped")).query(deletion).to_owned());
        assert_statement_snapshot!(
            "current-attribute-dropped-rows-delete-each-group-through-one-key-set",
            ExternallyBound::new(
                with_dropped_using(with_removals_alias(UnnestAliased::new(
                    with.query(Query::select().column(Alias::new("id")).from(anchor()).take())
                ))),
                arguments
            )
        );
    }

    /// An overwritten Entity's stored grain no staged row has is removed by
    /// its whole grain, for the overwritten Entities alone, through `NOT IN`,
    /// which PostgreSQL hashes instead of joining.
    #[test]
    fn a_grain_an_overwrite_does_not_restate_is_removed_by_hashed_membership() {
        assert_statement_snapshot!(
            "current-attribute-write-a-grain-an-overwrite-does-not-restate-is-removed-by-hashed-membership",
            vanished_rows(&ContextTarget::Live, anchor(), overwritten())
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
            dropped_rows(&target, anchor(), removals(&mut StatementArguments::default()))
                .deletion
                .to_string(PostgresQueryBuilder),
            vanished_rows(&target, anchor(), overwritten()).to_string(PostgresQueryBuilder),
        ] {
            assert!(delete.contains(r#"DELETE FROM "snap_5_stg"."current_attributes""#), "{delete}");
        }
    }
}
