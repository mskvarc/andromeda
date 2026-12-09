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
};
use andromeda_postgresql_encoding::array_literal::IntegerArrayLiteral;
use andromeda_postgresql_schema::current::Entities;
use andromeda_postgresql_seaquery::{
    branch::qualified,
    cast::cast,
    pg_array::{nullable_array, text_array},
    pg_type::PostgresType,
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

/// The identifiers of the Entities of `established`, as a `text[]` value.
pub(crate) fn established_ids(established: &[EstablishedEvolution]) -> SimpleExpr {
    let ids: Vec<&str> = established.iter().map(|evolution| evolution.id.as_str()).collect();
    cast(text_array(&ids), PostgresType::TextArray)
}

/// The evolutions of `established` under the columns of `evolved`: the key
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
pub(crate) fn established_rows(established: &[EstablishedEvolution], schema: Option<&DynIden>) -> SelectStatement {
    let held = nullable_array(established.iter().map(|evolution| evolution.held_type_keys.as_deref().map(held_literal)));
    let owed = established
        .iter()
        .map(|evolution| match evolution.memberships {
            EstablishedMemberships::Landed => false,
            EstablishedMemberships::Owed => true,
        })
        .collect::<Vec<bool>>();
    let mut bound = Query::select();
    bound
        .expr_as(unnest_of(established_ids(established)), Entities::Id)
        .expr_as(unnest_of(cast(held, PostgresType::TextArray)), HeldTypeKeys)
        .expr_as(unnest_of(cast(Expr::val(owed), PostgresType::BooleanArray)), OwesMemberships);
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
