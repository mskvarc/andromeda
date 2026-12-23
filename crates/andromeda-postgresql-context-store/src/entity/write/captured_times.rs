//! Giving the Entities a Snapshot captured the `createdAt` and `modifiedAt` they
//! were retrieved with.
//!
//! The insert and the update date every Entity at the instant their write was
//! accepted (clause 4.8), which is true of every write but one: a capture stores
//! what a query retrieved (clause 5.16.1.4), and that was entered and modified
//! before. The times are therefore put on the rows the capture has just written,
//! in its transaction, and the statements every other write runs hold no place
//! for them.

use crate::{entity::repo::EntityRepository, error::ContextStoreError};
use andromeda_context_space::{context_target::ContextTarget, snapshot_target::SnapshotTarget};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_schema::current::Entities;
use andromeda_postgresql_seaquery::{
    pg_array::{nullable_array, text_array},
    pg_type::PostgresType,
    statement::Statement,
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use andromeda_telemetry::statement::{ObservedStatement, observe_statement};
use sea_query::{Expr, ExprTrait, Func, Iden, IntoIden, Query, SimpleExpr, TableRef, UpdateStatement};
use sqlx::{Postgres, Transaction};

/// The staged times, `t`.
#[derive(Iden, Clone, Copy)]
#[iden = "t"]
struct Times;

/// The staging columns of `t`, in bind order.
fn times_columns() -> [UnnestColumn; 3] {
    [
        UnnestColumn::new(Entities::Id, PostgresType::TextArray),
        UnnestColumn::new(Entities::CreatedAt, PostgresType::TimestamptzArray),
        UnnestColumn::new(Entities::ModifiedAt, PostgresType::TimestamptzArray),
    ]
}

/// The update giving each Entity of `captured` in the branch `branch` the times
/// beside it, a missing one left as the write dated it.
///
/// ```sql
/// UPDATE entities SET created_at = COALESCE(t.created_at, entities.created_at),
///                     modified_at = COALESCE(t.modified_at, entities.modified_at)
/// FROM UNNEST($1::text[], $2::timestamptz[], $3::timestamptz[]) AS t(id, created_at, modified_at)
/// WHERE entities.id = t.id
/// ```
fn captured_times_statement(branch: &SnapshotTarget, captured: &[(&Identifier, EntitySystemTimes)]) -> UnnestAliased<UpdateStatement> {
    let ids: Vec<&str> = captured.iter().map(|(id, _)| id.as_str()).collect();
    let arrays = [
        text_array(&ids),
        nullable_array(captured.iter().map(|(_, times)| times.created_at)),
        nullable_array(captured.iter().map(|(_, times)| times.modified_at)),
    ];
    let columns = times_columns();
    let given = |column: Entities| -> SimpleExpr { Func::coalesce([Expr::col((Times, column)), Expr::col((Entities::Table, column))]).into() };
    let mut update = Query::update();
    update
        // clone: a table is named by the target every branch has
        .table(table_of(&ContextTarget::Snapshot(branch.clone()), Entities::Table))
        .values([Entities::CreatedAt, Entities::ModifiedAt].map(|column| (column, given(column))))
        .from(TableRef::FunctionCall(unnest_call(columns.iter().zip(arrays)), Times.into_iden()))
        .and_where(Expr::col((Entities::Table, Entities::Id)).equals((Times, Entities::Id)));
    UnnestAliased::new(update).with_columns(Times, &columns)
}

impl EntityRepository {
    /// Give each Entity of `captured`, which `tx` has written into the branch
    /// `branch` of a Snapshot, the times beside it (clause 4.8).
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError::Database`] when the statement fails.
    pub async fn date_captured_in_tx(
        tx: &mut Transaction<'_, Postgres>,
        branch: &SnapshotTarget,
        captured: &[(&Identifier, EntitySystemTimes)],
    ) -> Result<(), ContextStoreError> {
        if captured.is_empty() {
            return Ok(());
        }
        let done = captured_times_statement(branch, captured).to_query().execute(&mut **tx);
        observe_statement(ObservedStatement::EntityCapturedTimes, done).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::write::captured_times::captured_times_statement;
    use andromeda_context_space::{snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;

    /// An Entity answered without a time keeps the one its write gave it.
    #[test]
    fn a_captured_entity_takes_the_times_it_was_retrieved_with() {
        let key = SnapshotKey::try_from(5).expect("a positive key");
        let branch = SnapshotTarget::staging(key, "urn:ngsi-ld:Snapshot:s".parse().expect("a valid identifier"));
        let [first, second]: [Identifier; 2] = ["urn:ngsi-ld:Vehicle:1", "urn:ngsi-ld:Vehicle:2"].map(|id| id.parse().expect("a valid identifier"));
        let times = EntitySystemTimes {
            created_at: Some("2026-01-01T00:00:00Z".parse().expect("a valid instant")),
            modified_at: Some("2026-02-01T00:00:00Z".parse().expect("a valid instant")),
            deleted_at: None,
        };
        let undated = EntitySystemTimes { created_at: None, ..times };
        assert_statement_snapshot!(
            "captured-times-a-captured-entity-takes-the-times-it-was-retrieved-with",
            captured_times_statement(&branch, &[(&first, times), (&second, undated)])
        );
    }
}
