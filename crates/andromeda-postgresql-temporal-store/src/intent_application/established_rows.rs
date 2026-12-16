//! The Temporal Evolutions the commit's own entity writes established, as
//! the application reads them.
//!
//! The upsert proposes none of them, so `evolved` takes each from its
//! identity row as the entity write left it, which the statement's snapshot
//! sees, the write having run earlier in the same transaction, beside the
//! types the write found there before. The streams, the census and the
//! instance judgements then see what they see for an evolution the upsert
//! wrote.

use crate::intent_application::{
    established_evolution::{EstablishedEvolution, EstablishedMemberships},
    evolution_upsert::{Created, NewTypes, OldTypes, OwesMemberships},
    queue_guard::QueueGuard,
};
use andromeda_postgresql_encoding::array_literal::IntegerArrayLiteral;
use andromeda_postgresql_schema::current::Entities;
use andromeda_postgresql_seaquery::{
    branch::qualified,
    cast::cast,
    pg_type::PostgresType,
    statement_arguments::StatementArguments,
    statement_slot::Slot,
    unnest::unnest_of,
};
use andromeda_postgresql_stored_values::entity_type_name_key::EntityTypeNameKey;
use sea_query::{DynIden, Expr, ExprTrait, Iden, JoinType, Query, SelectStatement, SimpleExpr};

/// The Temporal Evolutions the upsert inserted or rewrote, `upserted`, under
/// the columns of `evolved`, when the commit established some evolutions
/// itself and proposes others.
#[derive(Iden, Clone, Copy)]
#[iden = "upserted"]
pub(crate) struct Upserted;

/// Alias `est`: the identity row of an Entity whose Temporal Evolution the
/// commit established.
#[derive(Iden, Clone, Copy)]
#[iden = "est"]
struct EstablishedRow;

/// Alias `eb`: one established evolution as the statement binds it.
#[derive(Iden, Clone, Copy)]
#[iden = "eb"]
struct EstablishedBinding;

/// The type keys an established evolution held before its write, as an
/// array literal, NULL where the write brought it into being,
/// `held_type_keys`, a column of `eb`.
#[derive(Iden, Clone, Copy)]
#[iden = "held_type_keys"]
struct HeldTypeKeys;

/// Whether `id` is one of the identifiers the array `established` holds:
/// `id IN (SELECT UNNEST(established))`.
///
/// An uncorrelated sublink, which PostgreSQL evaluates as one hashed subplan,
/// so each row probes a hash table; `id = ANY(established)` over a bound array
/// compares each row with every element.
pub(crate) fn among(id: SimpleExpr, established: SimpleExpr) -> SimpleExpr {
    id.in_subquery(Query::select().expr(unnest_of(established)).take())
}

/// The slots the established evolutions are supplied in: their Entities'
/// identifiers, the type keys each held before its write, and whether the
/// application owes the memberships of the types each gained.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct EstablishedSlots {
    /// The identifiers, as a `text[]`.
    ids: Slot,
    /// The held type keys, as array literals in a `text[]`.
    held: Slot,
    /// Whether the memberships are owed, as a `boolean[]`.
    owed: Slot,
    /// The guard that reads the three arrays as empty while an intent of the
    /// commit's Entities is queued; `None` for an unguarded statement.
    guard: Option<QueueGuard>,
}

impl EstablishedSlots {
    /// Supply the three arrays of `established` to a run whose statement
    /// `guard` holds back.
    pub(crate) fn supplied<'a>(arguments: &mut StatementArguments<'a>, established: &'a [EstablishedEvolution], guard: Option<QueueGuard>) -> EstablishedSlots {
        EstablishedSlots {
            guard,
            ids: arguments.value(established.iter().map(|evolution| evolution.id.as_str()).collect::<Vec<_>>()),
            held: arguments.value(
                established
                    .iter()
                    .map(|evolution| evolution.held_type_keys.as_deref().map(held_literal))
                    .collect::<Vec<_>>(),
            ),
            owed: arguments.value(
                established
                    .iter()
                    .map(|evolution| match evolution.memberships {
                        EstablishedMemberships::Landed => false,
                        EstablishedMemberships::Owed => true,
                    })
                    .collect::<Vec<bool>>(),
            ),
        }
    }

    /// `array`, or NULL where the guard holds; `array` itself unguarded.
    fn admitted(self, array: SimpleExpr) -> SimpleExpr {
        match self.guard {
            Some(guard) => guard.admitted(array),
            None => array,
        }
    }
}

/// The identifiers of the Entities of the established evolutions `slots`
/// names, as a `text[]` value.
pub(crate) fn established_ids(slots: EstablishedSlots) -> SimpleExpr {
    slots.admitted(cast(slots.ids.expr(), PostgresType::TextArray))
}

/// The established evolutions `slots` names under the columns of `evolved`: the key
/// and identifier of the identity row, whether the write brought the
/// evolution into being, the types the row holds and the types it held
/// before, and whether the application owes the memberships of the types it
/// gained.
///
/// ```sql
/// SELECT est.entity_key, est.id, eb.held_type_keys IS NULL, est.evolution_type_name_keys,
///        eb.held_type_keys::integer[], eb.owes_memberships
/// FROM (SELECT UNNEST($ids::text[]) AS id, UNNEST($held::text[]) AS held_type_keys,
///              UNNEST($owed::boolean[]) AS owes_memberships) AS eb
/// JOIN entities AS est ON est.id = eb.id
/// ```
///
/// The three arrays are of one length, so their unnests in one projection
/// advance together, one row per evolution. Each finds its identity row
/// through the unique identifier index.
pub(crate) fn established_rows(slots: EstablishedSlots, schema: Option<&DynIden>) -> SelectStatement {
    let mut bound = Query::select();
    bound
        .expr_as(unnest_of(established_ids(slots)), Entities::Id)
        .expr_as(unnest_of(slots.admitted(cast(slots.held.expr(), PostgresType::TextArray))), HeldTypeKeys)
        .expr_as(unnest_of(slots.admitted(cast(slots.owed.expr(), PostgresType::BooleanArray))), OwesMemberships);
    let held_keys = || Expr::col((EstablishedBinding, HeldTypeKeys));
    let mut rows = Query::select();
    rows.column((EstablishedRow, Entities::EntityKey))
        .column((EstablishedRow, Entities::Id))
        .expr_as(held_keys().is_null(), Created)
        .expr_as(Expr::col((EstablishedRow, Entities::EvolutionTypeNameKeys)), NewTypes)
        .expr_as(cast(held_keys(), PostgresType::IntegerArray), OldTypes)
        .column((EstablishedBinding, OwesMemberships))
        .from_subquery(bound, EstablishedBinding)
        .join(
            JoinType::InnerJoin,
            qualified(schema, Entities::Table).alias(EstablishedRow),
            Expr::col((EstablishedRow, Entities::Id)).equals((EstablishedBinding, Entities::Id)),
        );
    rows
}

/// The array literal of the type keys an evolution held, as the statement
/// binds it.
fn held_literal(type_keys: &[EntityTypeNameKey]) -> String {
    IntegerArrayLiteral::of(type_keys.iter().map(|key| i64::from(key.get()))).as_str().to_owned()
}
