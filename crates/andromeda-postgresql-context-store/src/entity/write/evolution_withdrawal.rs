//! Taking back the Temporal Evolution a create or update wrote when its
//! commit does not record that evolution's history in the same transaction.
//!
//! A create or update writes the evolution only for an Entity whose history
//! the commit may record inline, and decides that before it knows whether the
//! history lands inline: an Entity whose earlier history still waits in the
//! intent queue has its history queued behind it, and a write whose history
//! interprets to no typed intent records none. Such an Entity's identity row
//! and memberships go back to what the write would have left without the
//! evolution, so the evolution comes into being, or moves, where the history
//! that establishes it is applied.

use crate::{
    entity::{
        params::type_keys_literal,
        repo::EntityRepository,
        write::update_anchor::{HeldModifiedAt, HeldTypeKeys},
        written_evolution::{HeldEvolution, WrittenEvolution},
    },
    error::ContextStoreError,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_schema::current::{Entities, EntityTypeMembers};
use andromeda_postgresql_seaquery::{
    cast::cast,
    literal::false_literal,
    pg_array::{nullable_array, text_array},
    pg_type::PostgresType,
    statement::Statement,
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use andromeda_telemetry::statement::{ObservedStatement, observe_statement};
use sea_query::{CaseStatement, CommonTableExpression, Expr, ExprTrait, Iden, IntoIden, Keyword, Query, SimpleExpr, TableRef, WithClause, WithQuery};
use sqlx::{Postgres, Transaction};

/// The identity rows the withdrawal put back, `withdrawn`.
#[derive(Iden, Clone, Copy)]
#[iden = "withdrawn"]
struct Withdrawn;

/// The staged evolutions the withdrawal puts back, `w`.
#[derive(Iden, Clone, Copy)]
#[iden = "w"]
struct Withdrawal;

/// Whether a create minted the evolution with its memberships, `minted`, a
/// column of `w` and of `withdrawn`.
#[derive(Iden, Clone, Copy)]
#[iden = "minted"]
struct Minted;

/// The staging columns of `w`, in bind order.
fn withdrawal_columns() -> [UnnestColumn; 4] {
    [
        UnnestColumn::new(Entities::Id, PostgresType::TextArray),
        UnnestColumn::new(HeldModifiedAt, PostgresType::TimestamptzArray),
        UnnestColumn::new(HeldTypeKeys, PostgresType::TextArray),
        UnnestColumn::new(Minted, PostgresType::BooleanArray),
    ]
}

/// The withdrawal of each evolution of `evolutions`: the identity row's
/// evolution columns put back as the row held them before the write, and a
/// minted evolution's memberships taken off the Evolution's side.
///
/// ```sql
/// WITH withdrawn AS (UPDATE entities SET evolution_created_at = CASE WHEN w.held_modified_at IS NULL THEN NULL ELSE entities.evolution_created_at END,
///                                        evolution_modified_at = w.held_modified_at,
///                                        evolution_active_until = CASE WHEN w.held_modified_at IS NULL THEN NULL ELSE entities.evolution_active_until END,
///                                        evolution_type_name_keys = w.held_type_keys::integer[]
///                    FROM UNNEST($1::text[], $2::timestamptz[], $3::text[], $4::boolean[]) AS w(id, held_modified_at, held_type_keys, minted)
///                    WHERE entities.id = w.id RETURNING entities.entity_key, w.minted)
/// UPDATE entity_type_members SET is_evolution_member = FALSE WHERE entity_key IN (SELECT entity_key FROM withdrawn WHERE minted)
/// ```
///
/// A row that held an evolution keeps its `createdAt` and its activity
/// horizon, neither of which the update moved, and gets back its
/// `modifiedAt` and its types. A row that held none loses every evolution
/// column. Only a create writes memberships beside the evolution, and it
/// minted each row with the current state, so every membership it took off
/// the Evolution's side keeps its current flag.
fn withdrawal_statement(target: &ContextTarget, evolutions: &[WrittenEvolution]) -> UnnestAliased<WithQuery> {
    let ids: Vec<&str> = evolutions.iter().map(|evolution| evolution.id().as_str()).collect();
    let held: Vec<Option<&HeldEvolution>> = evolutions
        .iter()
        .map(|evolution| match evolution {
            WrittenEvolution::Minted(_) => None,
            WrittenEvolution::Merged { held, .. } => held.as_ref(),
        })
        .collect();
    let minted: Vec<bool> = evolutions
        .iter()
        .map(|evolution| match evolution {
            WrittenEvolution::Minted(_) => true,
            WrittenEvolution::Merged { .. } => false,
        })
        .collect();
    let arrays = [
        text_array(&ids),
        nullable_array(held.iter().map(|held| held.map(|held| held.modified_at))),
        nullable_array(
            held.iter()
                .map(|held| held.map(|held| type_keys_literal(held.type_keys.iter().copied()).as_str().to_owned())),
        ),
        Expr::val(minted),
    ];
    let columns = withdrawal_columns();
    let held_none = || Expr::col((Withdrawal, HeldModifiedAt)).is_null();
    let unless_none_held = |column: Entities| -> SimpleExpr {
        CaseStatement::new()
            .case(held_none(), Keyword::Null)
            .finally(Expr::col((Entities::Table, column)))
            .into()
    };
    let mut withdrawn = Query::update();
    withdrawn
        .table(table_of(target, Entities::Table))
        .values([
            (Entities::EvolutionCreatedAt, unless_none_held(Entities::EvolutionCreatedAt)),
            (Entities::EvolutionModifiedAt, Expr::col((Withdrawal, HeldModifiedAt))),
            (Entities::EvolutionActiveUntil, unless_none_held(Entities::EvolutionActiveUntil)),
            (
                Entities::EvolutionTypeNameKeys,
                cast(Expr::col((Withdrawal, HeldTypeKeys)), PostgresType::IntegerArray),
            ),
        ])
        .from(TableRef::FunctionCall(unnest_call(columns.iter().zip(arrays)), Withdrawal.into_iden()))
        .and_where(Expr::col((Entities::Table, Entities::Id)).equals((Withdrawal, Entities::Id)))
        .returning(Query::returning().exprs([Expr::col((Entities::Table, Entities::EntityKey)), Expr::col((Withdrawal, Minted))]));
    let mut memberships = Query::update();
    memberships
        .table(table_of(target, EntityTypeMembers::Table))
        .value(EntityTypeMembers::IsEvolutionMember, false_literal())
        .and_where(
            Expr::col(EntityTypeMembers::EntityKey)
                .in_subquery(Query::select().column(Entities::EntityKey).from(Withdrawn).and_where(Expr::col(Minted)).take()),
        );
    let mut with = WithClause::new();
    with.cte(CommonTableExpression::new().table_name(Withdrawn).query(withdrawn).to_owned());
    UnnestAliased::new(with.query(memberships)).with_columns(Withdrawal, &columns)
}

impl EntityRepository {
    /// Take back each evolution of `evolutions` that a create or update
    /// earlier in `tx` wrote (see [`withdrawal_statement`]).
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError::Database`] when the statement fails.
    pub async fn withdraw_written_evolutions_in_tx(
        tx: &mut Transaction<'_, Postgres>,
        target: &ContextTarget,
        evolutions: &[WrittenEvolution],
    ) -> Result<(), ContextStoreError> {
        if evolutions.is_empty() {
            return Ok(());
        }
        let done = withdrawal_statement(target, evolutions).to_query().execute(&mut **tx);
        observe_statement(ObservedStatement::EntityEvolutionWithdrawal, done).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity::{
            write::evolution_withdrawal::withdrawal_statement,
            written_evolution::{HeldEvolution, WrittenEvolution},
        },
        statement_text::text_of_query,
    };
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement::Statement};
    use andromeda_postgresql_stored_values::entity_type_name_key::EntityTypeNameKey;

    fn vehicle(index: u8) -> Identifier {
        format!("urn:ngsi-ld:Vehicle:{index}").parse().expect("a valid identifier")
    }

    fn withdrawn() -> Vec<WrittenEvolution> {
        vec![
            WrittenEvolution::Minted(vehicle(1)),
            WrittenEvolution::Merged { id: vehicle(2), held: None },
            WrittenEvolution::Merged {
                id: vehicle(3),
                held: Some(HeldEvolution {
                    modified_at: "2026-01-01T00:00:00Z".parse().expect("a valid instant"),
                    type_keys: vec![EntityTypeNameKey::from(7)],
                }),
            },
        ]
    }

    /// A row gets back the evolution it held before the write, or none, and
    /// only the memberships a create minted leave the Evolution's side.
    #[test]
    fn a_withdrawal_puts_each_evolution_back_as_its_row_held_it() {
        assert_statement_snapshot!(
            "evolution-withdrawal-a-withdrawal-puts-each-evolution-back-as-its-row-held-it",
            withdrawal_statement(&ContextTarget::Live, &withdrawn())
        );
    }

    #[test]
    fn a_snapshot_branch_withdraws_in_its_own_schema() {
        let key = SnapshotKey::try_from(5).expect("positive key");
        let id = "urn:ngsi-ld:Snapshot:s".parse().expect("valid snapshot uri");
        let target = ContextTarget::Snapshot(SnapshotTarget::staging(key, id));
        let sql = text_of_query(withdrawal_statement(&target, &withdrawn()).to_query());
        assert!(sql.contains(r#"UPDATE "snap_5_stg"."entities""#), "{sql}");
        assert!(sql.contains(r#"UPDATE "snap_5_stg"."entity_type_members""#), "{sql}");
    }
}
