//! The Temporal Evolutions an application writes, and the type memberships
//! their types gain.
//!
//! Clause 4.5.6 makes the Temporal Evolution "the Entity [...] as mandated by
//! clause 4.5.1", and clauses 5.6.11.4 and 5.6.12.4 add the Entity Type names a
//! write states that it does not hold yet to its list. No operation removes
//! one, so the list only grows, and the membership relation a temporal type
//! selection walks only gains rows.

use crate::intent_application::{
    established_rows::{Upserted, among, established_ids, established_rows},
    intent_source::{E, I, attribute_entry, intent, latest_entry_instant},
    staged_source::{StagedEvolutions, StagedSource, source_intents, source_intents_as},
};
use andromeda_postgresql_schema::{current::Entities, queue::TemporalAppendIntents, type_membership::MembershipSide};
use andromeda_postgresql_seaquery::{
    branch::qualified,
    conflict_image::Excluded,
    literal::{false_literal, true_literal},
    pg_array::{any, array_of_subquery, has_elements},
    returning_image::{New, Old},
    scalar_subquery::scalar_subquery,
    unnest::unnest_of,
};
use andromeda_postgresql_stored_form::{
    evolution_horizon::horizon_of,
    evolution_merge::ProposedEvolution,
    memberships::Memberships,
    type_list_union::{TypeListColumn, type_list_union},
    type_membership_moves::{Member, carried_among, membership_insert},
};
use sea_query::{
    CommonTableExpression,
    Cond,
    DynIden,
    Expr,
    ExprTrait,
    Func,
    Iden,
    InsertStatement,
    IntoIden,
    OnConflict,
    Order,
    Query,
    SelectStatement,
    SimpleExpr,
    UnionType,
    WindowStatement,
    WithClause,
    error::Error as SeaQueryError,
};

/// The Temporal Evolutions the statement wrote or the commit established,
/// `evolved`.
#[derive(Iden, Clone, Copy)]
#[iden = "evolved"]
pub(crate) struct Evolved;

/// Whether the evolution came into being with the statement or with the
/// commit's entity write rather than being extended, `created`, a column of
/// `evolved` and `grains`.
#[derive(Iden, Clone, Copy)]
#[iden = "created"]
pub(crate) struct Created;

/// The types the evolution is recorded under after the statement,
/// `new_types`, a column of `evolved`.
#[derive(Iden, Clone, Copy)]
#[iden = "new_types"]
pub(crate) struct NewTypes;

/// The types the evolution was recorded under before the statement or the
/// commit's entity write, null for one either brought into being,
/// `old_types`, a column of `evolved`.
#[derive(Iden, Clone, Copy)]
#[iden = "old_types"]
pub(crate) struct OldTypes;

/// Whether the application lands the memberships of the types the evolution
/// gained, `owes_memberships`, a column of `evolved`: false only for an
/// evolution a create minted with every membership on both sides.
#[derive(Iden, Clone, Copy)]
#[iden = "owes_memberships"]
pub(crate) struct OwesMemberships;

/// The insert of the memberships of the types an evolution gained,
/// `added_members`, whose only purpose is to run.
#[derive(Iden, Clone, Copy)]
#[iden = "added_members"]
struct AddedMembers;

/// Alias `gt`: one type an evolution is recorded under after the statement.
#[derive(Iden, Clone, Copy)]
#[iden = "gt"]
struct GainedTypeKey;

/// An intent of the source read for the types it states, `si`.
#[derive(Iden, Clone, Copy)]
#[iden = "si"]
struct StatingIntent;

/// The types the intents of an Entity state, gathered into one list,
/// `stated_types`.
#[derive(Iden, Clone, Copy)]
#[iden = "stated_types"]
struct StatedTypes;

/// The columns `evolved` and `upserted` carry.
fn evolution_columns() -> [DynIden; 6] {
    [
        Entities::EntityKey.into_iden(),
        Entities::Id.into_iden(),
        Created.into_iden(),
        NewTypes.into_iden(),
        OldTypes.into_iden(),
        OwesMemberships.into_iden(),
    ]
}

/// Add to `with` the evolutions of the Entities the intents of `source` state
/// types for, as `evolved`, and the membership rows of the types they gained,
/// as `added_members` ([`gained_memberships`]).
///
/// An evolution the commit's own entity write established is not proposed
/// to the upsert: the write left the identity row as the upsert would, so
/// `evolved` reads it from there ([`established_rows`]). The upsert
/// ([`evolutions_statement`]) runs for every other Entity, as `upserted`
/// beside them, and not at all where the commit established every evolution
/// its intents state types for.
///
/// # Errors
///
/// Returns [`SeaQueryError`] if a projection ever stops matching its column
/// list, which the fixed shapes here make unreachable.
pub(crate) fn with_evolutions(with: &mut WithClause, source: &StagedSource, schema: Option<&DynIden>) -> Result<(), SeaQueryError> {
    let mut evolved = CommonTableExpression::new();
    evolved.table_name(Evolved).columns(evolution_columns());
    match source.established() {
        StagedEvolutions::None => {
            evolved.query(evolutions_statement(source, schema, None)?);
        }
        StagedEvolutions::BesideProposed(established) => {
            with.cte(
                CommonTableExpression::new()
                    .table_name(Upserted)
                    .columns(evolution_columns())
                    .query(evolutions_statement(source, schema, Some(established_ids(established)))?)
                    .to_owned(),
            );
            let mut union = Query::select();
            union
                .columns(evolution_columns().map(|column| (Upserted, column)))
                .from(Upserted)
                .union(UnionType::All, established_rows(established, schema));
            evolved.query(union);
        }
        StagedEvolutions::Alone(established) => {
            evolved.query(established_rows(established, schema));
        }
    }
    with.cte(evolved).cte(
        CommonTableExpression::new()
            .table_name(AddedMembers)
            .query(gained_memberships(schema)?)
            .to_owned(),
    );
    Ok(())
}

/// The Temporal Evolution of every Entity an intent states types for, but
/// those `established` names, created when it is missing and given every
/// type those intents state that it lacks, returning its key, its identifier,
/// whether the insert created it and the types it had and has.
///
/// Clause 4.5.6 makes the Temporal Evolution "the Entity [...] as mandated by
/// clause 4.5.1", so an intent stating types brings it into being; one stating
/// none (every deletion among them) only extends one that exists. The conflict
/// action merges the stored evolution with the proposed row
/// ([`ProposedEvolution`]), reading it as the last writer to commit left it,
/// so a type a concurrent writer added is kept whichever of them commits
/// first.
///
/// A source can hold several intents of one Entity, and a conflict action may
/// change a row once per statement, so one row per Entity is inserted: every
/// type its intents state ([`stated_types`]), its first intent's instant as
/// `created_at` and its latest's as `modified_at`, which is what applying them
/// one after the other leaves.
///
/// A row the insert creates carries the activity horizon the attribute
/// entries of its intents reach ([`reached_horizon`]), so the history the
/// application records next leaves it as it is and the row keeps one version.
/// The conflict action leaves a stored horizon to the raise that follows.
fn evolutions_statement(source: &StagedSource, schema: Option<&DynIden>, established: Option<SimpleExpr>) -> Result<InsertStatement, SeaQueryError> {
    let mut select = Query::select();
    select
        .distinct_on([(I, TemporalAppendIntents::EntityId)])
        .expr(intent(TemporalAppendIntents::EntityId))
        .expr_window(
            Func::min(intent(TemporalAppendIntents::RecordedAt)),
            WindowStatement::partition_by((I, TemporalAppendIntents::EntityId)),
        )
        .expr(intent(TemporalAppendIntents::RecordedAt))
        .column((StatedTypes, TypeListColumn::EntityTypeNameKeys))
        .expr_window(reached_horizon(), WindowStatement::partition_by((I, TemporalAppendIntents::EntityId)));
    source_intents(&mut select, source);
    select
        .from_subquery(stated_types(source), StatedTypes)
        .and_where(Expr::col((StatedTypes, TypeListColumn::Id)).equals((I, TemporalAppendIntents::EntityId)))
        .and_where(has_elements(intent(TemporalAppendIntents::EntityTypeNameKeys)));
    if let Some(established) = established {
        select.and_where(among(intent(TemporalAppendIntents::EntityId), established).not());
    }
    select
        .order_by((I, TemporalAppendIntents::EntityId), Order::Asc)
        .order_by((I, TemporalAppendIntents::IntentKey), Order::Desc);
    let proposed = ProposedEvolution {
        created_at: Expr::col((Excluded, Entities::EvolutionCreatedAt)),
        modified_at: Expr::col((Excluded, Entities::EvolutionModifiedAt)),
        type_keys: Expr::col((Excluded, Entities::EvolutionTypeNameKeys)),
    };
    let merged = proposed.merged_into(Entities::Table);
    let mut statement = Query::insert();
    statement
        .into_table(qualified(schema, Entities::Table))
        .columns(
            [Entities::Id]
                .into_iter()
                .chain(merged.iter().map(|(column, _)| *column))
                .chain([Entities::EvolutionActiveUntil]),
        )
        .select_from(select)?
        .on_conflict(OnConflict::column(Entities::Id).values(merged).to_owned())
        .returning(Query::returning().exprs([
            Expr::col((New, Entities::EntityKey)),
            Expr::col((New, Entities::Id)),
            Expr::col((Old, Entities::EvolutionCreatedAt)).is_null(),
            Expr::col((New, Entities::EvolutionTypeNameKeys)),
            Expr::col((Old, Entities::EvolutionTypeNameKeys)),
            true_literal(),
        ]));
    Ok(statement)
}

/// The activity horizon the attribute entries of the intents of one Entity
/// reach, as a window aggregate partitioned by the Entity: the latest instant
/// any of them holds, rounded up ([`horizon_of`]). NULL when they hold none,
/// as an Evolution without an attribute instance has no horizon.
///
/// Each intent reads its own entries, so the source is read once.
fn reached_horizon() -> SimpleExpr {
    let mut latest = Query::select();
    latest
        .expr(Func::max(latest_entry_instant()))
        .from_function(unnest_of(intent(TemporalAppendIntents::Entries)), E)
        .and_where(attribute_entry());
    Func::max(horizon_of(scalar_subquery(latest))).into()
}

/// Every type the intents of `source` state, one list per Entity, under the
/// columns of [`type_list_union`]: each type once, in the order of the first
/// intent stating it.
fn stated_types(source: &StagedSource) -> SelectStatement {
    let mut lists = Query::select();
    lists
        .expr_as(Expr::col((StatingIntent, TemporalAppendIntents::EntityId)), TypeListColumn::Id)
        .expr_as(
            Expr::col((StatingIntent, TemporalAppendIntents::EntityTypeNameKeys)),
            TypeListColumn::EntityTypeNameKeys,
        )
        .expr_as(Expr::col((StatingIntent, TemporalAppendIntents::IntentKey)), TypeListColumn::ListRank);
    source_intents_as(&mut lists, source, StatingIntent);
    type_list_union(lists)
}

/// The membership rows of the types each evolution under `evolved` gained,
/// for the evolutions whose memberships the application owes: every type it
/// is recorded under that it was not, which is every type of one created.
///
/// It reads the types an upserted evolution had and has from the images the
/// upsert returned, never from `entities` itself: the row the upsert
/// replaced is the one it found after waiting on any concurrent writer, while
/// the relation read in the same `WITH` is the statement's snapshot. An
/// evolution the commit's entity write established is read from `entities`
/// beside the types that write answered it held: the commit has held its row
/// lock since that write, so the snapshot holds the row as the write left it.
/// An evolution only gains types, so no membership row ever leaves.
fn gained_memberships(schema: Option<&DynIden>) -> Result<InsertStatement, SeaQueryError> {
    let memberships = Memberships {
        side: MembershipSide::Evolution,
        schema,
    };
    let column = |name: DynIden| Expr::col((Evolved, name));
    let member = Member {
        key: column(Entities::EntityKey.into_iden()),
        id: column(Entities::Id.into_iden()),
    };
    let gained = column(OwesMemberships.into_iden()).and(column(Created.into_iden()).or(carried_among(column(OldTypes.into_iden())).not()));
    membership_insert(
        memberships,
        Query::select().from(Evolved).take(),
        column(NewTypes.into_iden()),
        member,
        Some(gained),
        false_literal(),
    )
}

/// The evolutions under `evolved` the statement created or gave a type, each
/// as its key, whether the statement created it and the types it gained: the
/// rows the application keeps the created keys of and counts the gained types
/// of into the stream census.
pub(crate) fn changed_evolutions() -> SelectStatement {
    let created = || Expr::col((Evolved, Created));
    let mut changed = Query::select();
    changed
        .column((Evolved, Entities::EntityKey))
        .expr(created())
        .expr(gained_types())
        .from(Evolved)
        .cond_where(Cond::any().add(created()).add(has_elements(gained_types())));
    changed
}

/// The types the evolution under `evolved` is recorded under after the
/// statement that it was not before, empty for one the statement created:
/// `ARRAY(SELECT gt FROM UNNEST(new_types) AS gt WHERE NOT gt = ANY(old_types))`.
fn gained_types() -> SimpleExpr {
    let mut gained = Query::select();
    gained
        .column(GainedTypeKey)
        .from_function(unnest_of(Expr::col((Evolved, NewTypes))), GainedTypeKey)
        .and_where(Expr::col(GainedTypeKey).eq(any(Expr::col((Evolved, OldTypes)))).not());
    array_of_subquery(gained.take())
}
