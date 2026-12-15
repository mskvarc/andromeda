//! The anchor of the batch update: the identity row write that counts the
//! write, stamps the clause 4.8 `modifiedAt`, holds the compare-and-set,
//! refuses a write stamped before the latest instant the Entity holds, and
//! sets the Temporal Evolution the write's history establishes.

use crate::{
    entity::{
        landed_entity::LandedEntity,
        mapper::stored_uri,
        predated_entity::PredatedEntity,
        write::{
            latest_instant::{LatestInstant, latest_instant, latest_where_refused, predates, unless_refused},
            staging::{StagedColumn, projected},
            statement_ctes::Proj,
            version_guard::{expectation, next_write_count},
        },
        written_evolution::{HeldEvolution, WrittenEvolution},
        written_states::WrittenStates,
    },
    error::ContextStoreError,
    store_invariant::StoreInvariant,
};
use andromeda_context_commit::store_instant::StoreInstant;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::system_instant::SystemInstant};
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_schema::current::{Entities, EntitySearch};
use andromeda_postgresql_seaquery::{
    returning_image::{New, Old},
    statement_slot::Slot,
};
use andromeda_postgresql_stored_form::{entity_sides::holds_current_state, evolution_merge::ProposedEvolution};
use andromeda_postgresql_stored_values::entity_type_name_key::EntityTypeNameKey;
use chrono::{DateTime, Utc};
use sea_query::{CaseStatement, Cond, DynIden, Expr, ExprTrait, Iden, IntoIden, Query, SimpleExpr, UpdateStatement};

/// The `modifiedAt` of the Temporal Evolution a row held before the update,
/// `held_modified_at`: a column of the anchor's answer, and of the evolutions
/// a withdrawal puts back.
#[derive(Iden, Clone, Copy)]
#[iden = "held_modified_at"]
pub(super) struct HeldModifiedAt;

/// The type keys of the Temporal Evolution a row held before the update,
/// `held_type_keys`: a column of the anchor's answer, and of the evolutions a
/// withdrawal puts back.
#[derive(Iden, Clone, Copy)]
#[iden = "held_type_keys"]
pub(super) struct HeldTypeKeys;

/// The columns the anchor answers each row it met under.
pub(super) fn anchor_columns() -> [DynIden; 6] {
    [
        Entities::EntityKey.into_iden(),
        Entities::Id.into_iden(),
        LatestInstant.into_iden(),
        StagedColumn::EstablishesEvolution.into_iden(),
        HeldModifiedAt.into_iden(),
        HeldTypeKeys.into_iden(),
    ]
}

/// The columns the update answers each row the anchor met under, after the
/// Entity and the transaction's instant.
pub(super) fn answered_columns() -> [DynIden; 4] {
    [
        LatestInstant.into_iden(),
        StagedColumn::EstablishesEvolution.into_iden(),
        HeldModifiedAt.into_iden(),
        HeldTypeKeys.into_iden(),
    ]
}

/// One row the update answers: the Entity, the transaction's instant, the
/// latest instant of a row it refused, whether the row was staged as
/// establishing the evolution, and the `modifiedAt` and type keys of the
/// evolution the row held.
pub(super) type UpdatedRow = (String, DateTime<Utc>, Option<DateTime<Utc>>, bool, Option<DateTime<Utc>>, Option<Vec<i32>>);

/// The update's anchor, `stamped`: each identity row holding a current state
/// whose expectation still holds, stamped and given its new expiries unless
/// it holds an instant later than `accepted_at`, with the key and identifier
/// of every row it met, the latest instant of each it refused, whether it was
/// staged as establishing the evolution, and the evolution each held. A row
/// whose current state a core deletion removed
/// keeps only its Temporal Evolution, which no core update reaches.
///
/// A row staged as establishing the evolution and not refused gets it merged
/// in place ([`ProposedEvolution`]): created and modified at `accepted_at`
/// under the Entity's types, as the commit's one intent for it states them,
/// in the same version of the row as the current state. The merge reads the
/// row the anchor locked, after any writer it waited on.
///
/// It finds each row through the unique identifier index, so its cost grows
/// with the batch whatever row estimate the plan was made for. A refused row
/// keeps its write count, which is how the returned images tell it apart.
/// The evolution columns it writes are in no index, so the update stays a
/// heap-only tuple.
pub(super) fn update_anchor(target: &ContextTarget, accepted_at: Slot) -> UpdateStatement {
    let refused = predates(latest_instant(Entities::Table), accepted_at.expr());
    let kept = |column: Entities| Expr::col((Entities::Table, column));
    let unchanged_count = Expr::col((New, Entities::WriteCount)).equals((Old, Entities::WriteCount));
    let mut anchor = Query::update();
    anchor
        .table(table_of(target, Entities::Table))
        .value(
            Entities::WriteCount,
            unless_refused(&refused, kept(Entities::WriteCount), next_write_count(Entities::Table)),
        )
        .value(Entities::ModifiedAt, unless_refused(&refused, kept(Entities::ModifiedAt), accepted_at.expr()))
        .value(
            Entities::ExpiresAt,
            unless_refused(&refused, kept(Entities::ExpiresAt), projected(Entities::ExpiresAt)),
        )
        .value(
            Entities::MinAttributeExpiresAt,
            unless_refused(&refused, kept(Entities::MinAttributeExpiresAt), projected(Entities::MinAttributeExpiresAt)),
        );
    let establishing = projected(StagedColumn::EstablishesEvolution).and(refused.not());
    let proposed = ProposedEvolution {
        created_at: accepted_at.expr(),
        modified_at: accepted_at.expr(),
        type_keys: projected(EntitySearch::EntityTypeNameKeys),
    };
    for (column, merged) in proposed.merged_into(Entities::Table) {
        let value: SimpleExpr = CaseStatement::new().case(establishing.clone(), merged).finally(kept(column)).into();
        anchor.value(column, value);
    }
    anchor
        .from(Proj)
        .cond_where(
            Cond::all()
                .add(Expr::col((Entities::Table, Entities::Id)).equals((Proj, Entities::Id)))
                .add(holds_current_state(Entities::Table))
                .add(expectation(Proj, Entities::Table)),
        )
        .returning(Query::returning().exprs([
            Expr::col((Entities::Table, Entities::EntityKey)),
            Expr::col((Entities::Table, Entities::Id)),
            latest_where_refused(unchanged_count, latest_instant(Old)),
            projected(StagedColumn::EstablishesEvolution),
            Expr::col((Old, Entities::EvolutionModifiedAt)),
            Expr::col((Old, Entities::EvolutionTypeNameKeys)),
        ]));
    anchor
}

/// What the update wrote, from the rows it answered: each Entity it landed
/// with the instant of its transaction, each it refused with the latest
/// instant it holds, and the evolution of each landed Entity staged as
/// establishing it, beside the evolution its row held before.
///
/// # Errors
///
/// Returns [`ContextStoreError`] when an answered identifier is not a valid
/// URI, or a row held only half of an evolution.
pub(super) fn written_states(rows: Vec<UpdatedRow>) -> Result<WrittenStates, ContextStoreError> {
    let mut written = WrittenStates::none();
    for (id, committed_at, latest, establishes, held_modified_at, held_type_keys) in rows {
        let id = stored_uri(&id)?;
        if let Some(latest) = latest {
            written.written.predated.push(PredatedEntity {
                id,
                latest: SystemInstant::new(latest),
            });
            continue;
        }
        if establishes {
            written.evolutions.push(WrittenEvolution::Merged {
                id: Identifier::clone(&id), // clone: the identifier is both landed and established.
                held: held_evolution(held_modified_at, held_type_keys)?,
            });
        }
        written.written.landed.push(LandedEntity {
            id,
            committed_at: StoreInstant::new(committed_at),
        });
    }
    Ok(written)
}

/// The evolution a row held, from its `modifiedAt` and type keys: none where
/// it held neither.
///
/// # Errors
///
/// Returns [`StoreInvariant::PartialHeldEvolution`] where it held only one.
fn held_evolution(modified_at: Option<DateTime<Utc>>, type_keys: Option<Vec<i32>>) -> Result<Option<HeldEvolution>, StoreInvariant> {
    match (modified_at, type_keys) {
        (Some(modified_at), Some(type_keys)) => Ok(Some(HeldEvolution {
            modified_at,
            type_keys: type_keys.into_iter().map(EntityTypeNameKey::from).collect(),
        })),
        (None, None) => Ok(None),
        (Some(_), None) | (None, Some(_)) => Err(StoreInvariant::PartialHeldEvolution),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity::{
            write::update_anchor::{update_anchor, written_states},
            written_evolution::{HeldEvolution, WrittenEvolution},
        },
        error::ContextStoreError,
        store_invariant::StoreInvariant,
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, externally_bound::ExternallyBound, statement_arguments::StatementArguments};
    use andromeda_postgresql_stored_values::entity_type_name_key::EntityTypeNameKey;
    use chrono::{DateTime, Utc};
    use pretty_assertions::assert_eq;

    fn vehicle(index: u8) -> Identifier {
        format!("urn:ngsi-ld:Vehicle:{index}").parse().expect("a valid identifier")
    }

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().expect("a valid instant")
    }

    /// The compare-and-set version is the row's key and write count, which
    /// the anchor compares with what the caller read and moves by one; the
    /// clause 4.8 `modifiedAt` is stamped with the instant the commit was
    /// accepted at, and is not the version: two writes accepted in the same
    /// microsecond stamp the same one.
    ///
    /// Clause 4.8: the anchor refuses a write stamped before the latest
    /// instant the Entity holds, its current state's, its Temporal
    /// Evolution's or a queued write's, read from the row it writes, by
    /// keeping every column it sets, write count and evolution included, and
    /// the row answers that instant.
    ///
    /// Clauses 4.5.6, 4.8, 5.6.11.4 and 5.6.12.4: a row staged as establishing
    /// the evolution and not refused gets the commit's instant and the
    /// Entity's types merged into its evolution by the rules the history
    /// upsert merges by, and answers the evolution it held; every other row
    /// keeps the evolution it holds.
    #[test]
    fn the_anchor_counts_stamps_refuses_and_merges_the_evolution() {
        let mut arguments = StatementArguments::default();
        let accepted_at = arguments.value(at("2026-01-01T00:00:00Z"));
        assert_statement_snapshot!(
            "update-anchor-the-anchor-counts-stamps-refuses-and-merges-the-evolution",
            ExternallyBound::new(update_anchor(&ContextTarget::Live, accepted_at), arguments)
        );
    }

    /// Only a landed Entity staged as establishing has its evolution written,
    /// and a row holding none is one the update brought into being.
    #[test]
    fn a_landed_establishing_entity_reports_the_evolution_its_row_held() {
        let held_at = at("2026-01-01T00:00:00Z");
        let rows = vec![
            (vehicle(1).to_string(), held_at, None, true, Some(held_at), Some(vec![7, 9])),
            (vehicle(2).to_string(), held_at, None, true, None, None),
            (vehicle(3).to_string(), held_at, None, false, Some(held_at), Some(vec![7])),
            (
                vehicle(4).to_string(),
                held_at,
                Some(at("2026-02-01T00:00:00Z")),
                true,
                Some(held_at),
                Some(vec![7]),
            ),
        ];
        let written = written_states(rows).expect("the rows decode");
        assert_eq!(
            written.evolutions,
            vec![
                WrittenEvolution::Merged {
                    id: vehicle(1),
                    held: Some(HeldEvolution {
                        modified_at: held_at,
                        type_keys: vec![EntityTypeNameKey::from(7), EntityTypeNameKey::from(9)],
                    }),
                },
                WrittenEvolution::Merged { id: vehicle(2), held: None },
            ]
        );
        assert_eq!(written.written.landed.len(), 3);
        assert_eq!(written.written.predated.len(), 1);
    }

    #[test]
    fn a_row_holding_half_an_evolution_breaks_the_store_invariant() {
        let held_at = at("2026-01-01T00:00:00Z");
        let rows = vec![(vehicle(1).to_string(), held_at, None, true, Some(held_at), None)];
        let failure = written_states(rows).expect_err("half an evolution is refused");
        assert!(
            matches!(failure, ContextStoreError::Invariant(StoreInvariant::PartialHeldEvolution)),
            "{failure:?}"
        );
    }
}
