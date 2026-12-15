//! The identity rows a batch insert mints, or revives where an Entity holds
//! its Temporal Evolution alone.
//!
//! Every identity row a create writes is created and modified at the instant
//! the commit was accepted at (clause 4.8), minted with the Temporal
//! Evolution of an Entity staged as establishing one, and refused where the
//! row holds an instant later than that one.

use crate::{
    entity::write::{
        latest_instant::{latest_instant, latest_where_refused, predates, unless_refused},
        staging::{StagedColumn, projected},
        statement_ctes::Proj,
        version_guard::next_write_count,
    },
    error::ContextStoreError,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_schema::current::{Entities, EntitySearch};
use andromeda_postgresql_seaquery::{
    conflict_image::Excluded,
    pg_array::has_elements,
    returning_image::{New, Old},
    statement_slot::Slot,
};
use andromeda_postgresql_stored_form::evolution_horizon::horizon_of;
use sea_query::{CaseStatement, Expr, ExprTrait, Func, InsertStatement, Keyword, OnConflict, Query, SelectStatement, SimpleExpr};

/// The identity insert of a create, `stamped`: each staged entity created and
/// modified at `accepted_at`, minted with its Temporal Evolution where it is
/// staged as establishing one, returning its key, its identifier, whether the
/// insert minted the row with that evolution, and the latest instant of an
/// identity row it left without a current state for holding a later one.
///
/// # Errors
///
/// Returns [`ContextStoreError::StatementBuild`] if the projection ever stops
/// matching the column list, which the fixed shape makes unreachable.
pub(super) fn identity_insert(target: &ContextTarget, accepted_at: Slot) -> Result<InsertStatement, ContextStoreError> {
    let mut identity = Query::insert();
    let current_state = [Entities::CreatedAt, Entities::ModifiedAt, Entities::ExpiresAt, Entities::MinAttributeExpiresAt];
    let evolution = [
        Entities::EvolutionCreatedAt,
        Entities::EvolutionModifiedAt,
        Entities::EvolutionTypeNameKeys,
        Entities::EvolutionActiveUntil,
    ];
    identity
        .into_table(table_of(target, Entities::Table))
        .columns([Entities::Id].into_iter().chain(current_state).chain(evolution))
        .select_from(minted_identities(accepted_at))?;
    let refused = predates(latest_instant(Entities::Table), accepted_at.expr());
    let mut revival = OnConflict::column(Entities::Id);
    for column in current_state {
        revival.value(
            column,
            unless_refused(&refused, Expr::col((Entities::Table, column)), Expr::col((Excluded, column))),
        );
    }
    revival.value(
        Entities::WriteCount,
        unless_refused(&refused, Expr::col((Entities::Table, Entities::WriteCount)), next_write_count(Entities::Table)),
    );
    let left_without_state = Expr::col((New, Entities::CreatedAt)).is_null();
    let latest_held = latest_instant(Old);
    identity
        .on_conflict(revival.action_and_where(Expr::col((Entities::Table, Entities::CreatedAt)).is_null()).to_owned())
        .returning(
            Query::returning().exprs([
                Expr::col((New, Entities::EntityKey)),
                Expr::col((New, Entities::Id)),
                Expr::col((Old, Entities::EntityKey))
                    .is_null()
                    .and(Expr::col((New, Entities::EvolutionCreatedAt)).is_not_null()),
                latest_where_refused(left_without_state, latest_held),
            ]),
        );
    Ok(identity)
}

/// The identity rows a create mints from `proj`, in the insert's column
/// order: created and modified at `accepted_at`, and minted with the Temporal
/// Evolution of an entity staged as establishing one. The activity horizon of
/// an Evolution with attribute instances covers the later of `accepted_at`
/// and the latest `observedAt` staged for it (`GREATEST` skips a NULL one),
/// the latest instant its history records.
pub(super) fn minted_identities(accepted_at: Slot) -> SelectStatement {
    let established_when =
        |condition: SimpleExpr, value: SimpleExpr| -> SimpleExpr { CaseStatement::new().case(condition, value).finally(Keyword::Null).into() };
    let established = |value: SimpleExpr| established_when(projected(StagedColumn::EstablishesEvolution), value);
    let recorded_instances = projected(StagedColumn::EstablishesEvolution).and(has_elements(projected(EntitySearch::AttributeInstanceNameKeys)));
    let reached = Func::greatest([accepted_at.expr(), projected(StagedColumn::LatestObservedAt)]).into();
    Query::select()
        .expr(projected(Entities::Id))
        .expr(accepted_at.expr())
        .expr(accepted_at.expr())
        .expr(projected(Entities::ExpiresAt))
        .expr(projected(Entities::MinAttributeExpiresAt))
        .expr(established(accepted_at.expr()))
        .expr(established(accepted_at.expr()))
        .expr(established(projected(EntitySearch::EntityTypeNameKeys)))
        .expr(established_when(recorded_instances, horizon_of(reached)))
        .from(Proj)
        .take()
}
