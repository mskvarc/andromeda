//! The `ordinal` a statement stores for a staged row or moved grain, from the
//! placement it is staged at.
//!
//! A staged row or moved grain carries an absolute `ordinal`, a `shift` of
//! its stored ordinal, or, for a new instance, the grain of the kept row it
//! follows and its `rank`. Every sub-statement of one statement reads the
//! statement's snapshot, so the stored ordinal a shift or a rank is added to
//! is the one the row held before the statement, even where the same
//! statement shifts or rewrites that row. A placement a statement cannot
//! resolve, a shift on a row no grain stores or a kept row that is not
//! stored, yields NULL, which the `NOT NULL` of `ordinal` refuses.

use crate::current_attribute::staging::{Instances, PlacementColumn};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_schema::current::{CurrentAttributes, Entities};
use andromeda_postgresql_seaquery::{fenced_relation::FencedRelation, literal::int_literal, scalar_subquery::scalar_subquery};
use sea_query::{CaseStatement, DynIden, Expr, ExprTrait, Func, Iden, Query, SimpleExpr};

/// The stored row a new instance follows, `before`.
#[derive(Iden, Clone, Copy)]
#[iden = "before"]
struct Before;

/// The ordinal the stored row a fenced staged row or moved grain reaches
/// takes, its absolute one or its stored one shifted:
/// `COALESCE(<staged>.ordinal, current_attributes.ordinal + <staged>.shift)`.
pub(crate) fn kept_ordinal(staged: &FencedRelation) -> SimpleExpr {
    let shifted = Expr::col((CurrentAttributes::Table, CurrentAttributes::Ordinal)).add(staged.column(PlacementColumn::Shift));
    Func::coalesce([staged.column(CurrentAttributes::Ordinal), shifted]).into()
}

/// The ordinal a staged row of an Entity `anchor` holds, for which no row is
/// stored, is inserted at: its absolute one, or the stored ordinal of the kept
/// row it follows plus its rank, or its rank less one when no kept row
/// precedes it:
/// `COALESCE(instances.ordinal, CASE WHEN instances.after_attribute_name_key IS NULL THEN instances.rank - 1
/// ELSE (SELECT before.ordinal FROM current_attributes AS before WHERE before.entity_key = anchor.entity_key
/// AND before.attribute_name_key = instances.after_attribute_name_key AND before.dataset_key = instances.after_dataset_key) +
/// instances.rank END)`.
///
/// The kept row is reached by its full primary key, one probe of
/// `pk_ca_grain` per new instance.
pub(crate) fn added_ordinal(target: &ContextTarget, anchor: &DynIden) -> SimpleExpr {
    let staged = |column: PlacementColumn| Expr::col((Instances, column));
    let before = Query::select()
        .column((Before, CurrentAttributes::Ordinal))
        .from_as(table_of(target, CurrentAttributes::Table), Before)
        .and_where(Expr::col((Before, CurrentAttributes::EntityKey)).equals((anchor.clone(), Entities::EntityKey)))
        .and_where(Expr::col((Before, CurrentAttributes::AttributeNameKey)).equals((Instances, PlacementColumn::AfterAttributeNameKey)))
        .and_where(Expr::col((Before, CurrentAttributes::DatasetKey)).equals((Instances, PlacementColumn::AfterDatasetKey)))
        .take();
    let ranked: SimpleExpr = CaseStatement::new()
        .case(
            staged(PlacementColumn::AfterAttributeNameKey).is_null(),
            staged(PlacementColumn::Rank).sub(int_literal(1)),
        )
        .finally(scalar_subquery(before).add(staged(PlacementColumn::Rank)))
        .into();
    Func::coalesce([Expr::col((Instances, CurrentAttributes::Ordinal)), ranked]).into()
}

#[cfg(test)]
mod tests {
    use crate::current_attribute::placed_ordinal::{added_ordinal, kept_ordinal};
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, fenced_relation::FencedRelation};
    use sea_query::{Alias, IntoIden, PostgresQueryBuilder, Query};

    /// An absolute ordinal wins; a shifted one adds the shift to the ordinal
    /// the stored row holds.
    #[test]
    fn a_kept_row_takes_its_absolute_ordinal_or_its_stored_one_shifted() {
        let staged = FencedRelation::new(Query::select().take(), Alias::new("restated"));
        pretty_assertions::assert_eq!(
            Query::select().expr(kept_ordinal(&staged)).take().to_string(PostgresQueryBuilder),
            r#"SELECT COALESCE("restated"."ordinal", "current_attributes"."ordinal" + "restated"."shift")"#
        );
    }

    /// A new instance's kept predecessor is read from the target's own
    /// relation, a Snapshot branch's included.
    #[test]
    fn a_new_instance_reads_the_ordinal_of_its_predecessor_in_its_own_branch() {
        let key = SnapshotKey::try_from(5).expect("positive key");
        let target = ContextTarget::Snapshot(SnapshotTarget::staging(key, "urn:ngsi-ld:Snapshot:s".parse().expect("valid snapshot uri")));
        assert_statement_snapshot!(
            "placed-ordinal-a-new-instance-reads-the-ordinal-of-its-predecessor-in-its-own-branch",
            Query::select().expr(added_ordinal(&target, &Alias::new("ents").into_iden())).take()
        );
    }
}
