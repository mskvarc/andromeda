//! The instance claims and the Scope rows an application records from the
//! entries of its source.
//!
//! An `instanceId` a write supplies (clause 4.5.7) names one instance of an
//! attribute across every `datasetId`, whoever minted it, so its entries first
//! read the history rows they replace, and in the live branch release the claims
//! those held and stake their own. An instance the broker names itself is new,
//! so its entry replaces and releases nothing. It is claimed only where another
//! entry of the source supplies its identifier, which a client can have read
//! while both were queued. A Scope entry is recorded under its write identity
//! (clause 4.18).

use crate::intent_application::{
    deletion_judgement::{created_by_application, scope_ended_before_evolution},
    intent_source::{E, entry, entry_kind_in, intent, intent_entity_key, write_ordinal},
    recorded_entries::{entries_with_evolution, recorded_attribute_entries},
    replaced_rows::REPLACED_ROW_COLUMNS,
    scope_judgement::recorded_scope_entry,
    staged_source::StagedSource,
};
use andromeda_postgresql_query::one_time_gate::{among, materialized};
use andromeda_postgresql_schema::{
    current::Entities,
    queue::TemporalAppendIntents,
    temporal::{AttributeHistory, AttributeHistoryInstanceClaims, ScopeHistory, TemporalAttributeStreams},
    temporal_intent::TemporalEntry,
};
use andromeda_postgresql_seaquery::{branch::qualified, pg_array::among_selected};
use andromeda_postgresql_stored_form::history_entry_values::scope_entry_values;
use andromeda_postgresql_stored_values::temporal_entry_kind::TemporalEntryKind;
use andromeda_postgresql_temporal_query::alias::Te;
use sea_query::{
    CommonTableExpression,
    Condition,
    DeleteStatement,
    DynIden,
    Expr,
    ExprTrait,
    Func,
    Iden,
    InsertStatement,
    OnConflict,
    OverStatement,
    Query,
    SelectStatement,
    SimpleExpr,
    UnionType,
    WindowStatement,
    WithClause,
    error::Error as SeaQueryError,
};

/// The Scope insert a statement recording other rows runs beside them,
/// `recorded_scope`, whose only purpose is to run.
#[derive(Iden, Clone, Copy)]
#[iden = "recorded_scope"]
struct RecordedScope;

/// The sibling-stream alias the instance replacement searches, `s2`.
#[derive(Iden, Clone, Copy)]
#[iden = "s2"]
struct S2;

/// The instances the entries name, each beside every stream that may hold it,
/// `sought`.
#[derive(Iden, Clone, Copy)]
#[iden = "sought"]
struct Sought;

/// The instances whose claims the entries stake again, `released`.
#[derive(Iden, Clone, Copy)]
#[iden = "released"]
struct Released;

/// The attribute entries the application records whose write supplied their
/// `instanceId`.
fn supplied_entries(source: &StagedSource, schema: Option<&DynIden>) -> SelectStatement {
    let mut select = recorded_attribute_entries(source, schema);
    select.and_where(entry(TemporalEntry::VerbatimInstanceId).is_not_null());
    select
}

/// The instances the entries name (clause 4.5.7), each beside every stream of
/// its attribute: an `instanceId` names one instance of the attribute across
/// every `datasetId`, so any sibling stream may hold the row.
fn sought_instances(source: &StagedSource, schema: Option<&DynIden>) -> SelectStatement {
    let mut sought = supplied_entries(source, schema);
    sought
        .column((S2, TemporalAttributeStreams::StreamKey))
        .expr_as(entry(TemporalEntry::GeneratedInstanceId), TemporalEntry::GeneratedInstanceId)
        .expr_as(entry(TemporalEntry::VerbatimInstanceId), TemporalEntry::VerbatimInstanceId)
        .from_as(qualified(schema, TemporalAttributeStreams::Table), S2)
        .and_where(Expr::col((S2, TemporalAttributeStreams::EntityKey)).eq(intent_entity_key(schema)))
        .and_where(Expr::col((S2, TemporalAttributeStreams::AttributeNameKey)).equals((E, TemporalEntry::AttributeNameKey)));
    sought
}

/// Whether the columns `row` hold one of the rows `gathered` selects, each of
/// its columns naming the one to compare with.
///
/// The values of each column are gathered into an array before the table is
/// read, which its index narrows by, and the row as a whole is tested on what
/// the arrays admit. PostgreSQL runs each part once. Joined to the entries, the
/// table is read by a plan that follows estimates of a set the planner cannot
/// count, and a delete carries every joined relation whole beside each row, the
/// intent with all its entries among them, which costs the square of their
/// number.
fn among_gathered<const N: usize>(row: [SimpleExpr; N], gathered: [SimpleExpr; N], from: impl Fn() -> SelectStatement) -> Condition {
    // clone: each value is selected alone and beside the others.
    let whole = from().exprs(gathered.clone()).take();
    let columns = row.iter().cloned().zip(gathered);
    columns
        .fold(Condition::all(), |narrowed, (column, value)| {
            narrowed.add(among_selected(column, from().distinct().expr(value).take()))
        })
        .add(among(Expr::tuple(row), whole))
}

/// The history rows holding a [`Sought`] instance in the identifier column
/// `column`, which `named` says the row of an instance fills.
///
/// The arrays of streams and identifiers narrow a rowstore chunk by the partial
/// index over the column and a converted one by its segment index and bloom
/// summary, and each batch is decompressed once for all of them. Sought one
/// instance at a time, every instance would decompress the batches of its
/// stream in every converted chunk again, no bound on `recorded_at` leaving any
/// out.
fn held_instances(schema: Option<&DynIden>, column: AttributeHistory, identifier: TemporalEntry, named: &SimpleExpr) -> SelectStatement {
    let history = |column: AttributeHistory| Expr::col((AttributeHistory::Table, column));
    Query::select()
        .columns(REPLACED_ROW_COLUMNS.map(|column| (AttributeHistory::Table, column)))
        .from(qualified(schema, AttributeHistory::Table))
        .cond_where(among_gathered(
            [history(AttributeHistory::StreamKey), history(column)],
            [Expr::col((Sought, TemporalAttributeStreams::StreamKey)), Expr::col((Sought, identifier))],
            // clone: every read of the instances is narrowed alike.
            || Query::select().from(Sought).and_where(named.clone()).take(),
        ))
        .take()
}

/// The history rows the entries replace, by stream, write clock and
/// `instanceId`: those holding an instance an entry names, each sought in the
/// one identifier column a row of that instance fills, the UUID of an
/// identifier in the form the broker mints, else its text.
pub(crate) fn replaced_instances_statement(source: &StagedSource, schema: Option<&DynIden>) -> SelectStatement {
    let generated = || Expr::col((Sought, TemporalEntry::GeneratedInstanceId));
    let mut replaced = held_instances(
        schema,
        AttributeHistory::GeneratedInstanceId,
        TemporalEntry::GeneratedInstanceId,
        &generated().is_not_null(),
    );
    let verbatim = held_instances(
        schema,
        AttributeHistory::VerbatimInstanceId,
        TemporalEntry::VerbatimInstanceId,
        &generated().is_null(),
    );
    replaced
        .union(UnionType::All, verbatim)
        .with_cte(materialized(sought_instances(source, schema), Sought));
    replaced
}

/// Release the instance claims the entries are about to stake again,
/// so a replacement is not refused as a conflict with the instance it
/// replaces.
pub(crate) fn released_claims_statement(source: &StagedSource, schema: Option<&DynIden>) -> DeleteStatement {
    let mut supplied = supplied_entries(source, schema);
    supplied
        .column((Te, Entities::EntityKey))
        .expr_as(entry(TemporalEntry::AttributeNameKey), TemporalEntry::AttributeNameKey)
        .expr_as(entry(TemporalEntry::VerbatimInstanceId), TemporalEntry::VerbatimInstanceId);
    let claim = |column: AttributeHistoryInstanceClaims| Expr::col((AttributeHistoryInstanceClaims::Table, column));
    Query::delete()
        .from_table(qualified(schema, AttributeHistoryInstanceClaims::Table))
        .cond_where(among_gathered(
            [
                claim(AttributeHistoryInstanceClaims::EntityKey),
                claim(AttributeHistoryInstanceClaims::AttributeNameKey),
                claim(AttributeHistoryInstanceClaims::VerbatimInstanceId),
            ],
            [
                Expr::col((Released, Entities::EntityKey)),
                Expr::col((Released, TemporalEntry::AttributeNameKey)),
                Expr::col((Released, TemporalEntry::VerbatimInstanceId)),
            ],
            || Query::select().from(Released).take(),
        ))
        .with_cte(materialized(supplied, Released))
        .take()
}

/// The recorded attribute entries under `claimed`, each beside the identifier an
/// entry of the source supplied for its instance.
#[derive(Iden, Clone, Copy)]
#[iden = "claimed"]
struct Claimed;

/// The identifier an entry of the source supplied for the instance of an entry
/// under the UUID both hold, `supplied_instance_id`, a column of `claimed`; NULL
/// where none did.
#[derive(Iden, Clone, Copy)]
#[iden = "supplied_instance_id"]
struct SuppliedInstanceId;

/// Every attribute entry the application records with its Entity, its
/// attribute, the `instanceId` its write supplied and the one any entry of the
/// source supplied for its instance.
///
/// One pass over the source finds the entries that share an instance: a search
/// of the source for each entry costs the square of its size.
fn entries_beside_supplied(source: &StagedSource, schema: Option<&DynIden>) -> SelectStatement {
    let mut select = recorded_attribute_entries(source, schema);
    let one_instance = WindowStatement::partition_by((Te, Entities::EntityKey))
        .partition_by((E, TemporalEntry::AttributeNameKey))
        .partition_by((E, TemporalEntry::GeneratedInstanceId))
        .take();
    select
        .column((Te, Entities::EntityKey))
        .expr_as(entry(TemporalEntry::AttributeNameKey), TemporalEntry::AttributeNameKey)
        .expr_as(entry(TemporalEntry::VerbatimInstanceId), TemporalEntry::VerbatimInstanceId)
        .expr_window_as(entry(TemporalEntry::VerbatimInstanceId).max(), one_instance, SuppliedInstanceId);
    select
}

/// Stake a claim on every `(entity, attribute, instanceId)` an entry supplied,
/// the identifier as text whatever column its history row holds it in, once for
/// each entry of that instance: one the broker named stakes the identifier
/// another entry supplied for it.
///
/// The claims' primary key refuses two instances of one attribute naming one
/// `instanceId`, within the source or against another writer, so the insert
/// carries no `ON CONFLICT`.
pub(crate) fn claims_statement(source: &StagedSource, schema: Option<&DynIden>) -> Result<InsertStatement, SeaQueryError> {
    let claimed: SimpleExpr = Func::coalesce([
        Expr::col((Claimed, TemporalEntry::VerbatimInstanceId)),
        Expr::col((Claimed, SuppliedInstanceId)),
    ])
    .into();
    let select = Query::select()
        .column((Claimed, Entities::EntityKey))
        .column((Claimed, TemporalEntry::AttributeNameKey))
        .expr(claimed.clone())
        .from_subquery(entries_beside_supplied(source, schema), Claimed)
        .and_where(claimed.is_not_null())
        .take();
    let mut statement = Query::insert();
    statement
        .into_table(qualified(schema, AttributeHistoryInstanceClaims::Table))
        .columns([
            AttributeHistoryInstanceClaims::EntityKey,
            AttributeHistoryInstanceClaims::AttributeNameKey,
            AttributeHistoryInstanceClaims::VerbatimInstanceId,
        ])
        .select_from(select)?;
    Ok(statement)
}

/// The Scope entries of Entities with a Temporal Evolution, events and
/// assertions alike, without the end of a Scope the evolution came after
/// ([`scope_ended_before_evolution`]).
fn scope_entries(source: &StagedSource, schema: Option<&DynIden>) -> SelectStatement {
    let mut select = entries_with_evolution(
        source,
        schema,
        entry_kind_in(&[TemporalEntryKind::Scope.code(), TemporalEntryKind::ScopeAssertion.code()]),
    );
    select.and_where(scope_ended_before_evolution(created_by_application(source)).not());
    select
}

/// The `scope_history` row of every Scope entry the application records
/// (clause 4.18), with the values a temporal read of the live branch projects
/// from the entry while it is still queued: every event, and every assertion
/// of a Scope not already in force at its write.
///
/// The conflict target is the write identity, which is what names a Scope
/// row: clause 4.5.6 gives the temporal Scope no `instanceId`. An entry
/// recorded once is never recorded twice.
pub(crate) fn scope_history_statement(source: &StagedSource, schema: Option<&DynIden>) -> Result<InsertStatement, SeaQueryError> {
    let (value_columns, values): (Vec<ScopeHistory>, Vec<SimpleExpr>) = scope_entry_values(entry).into_iter().unzip();
    let mut select = scope_entries(source, schema);
    select
        .cond_where(recorded_scope_entry(source, schema))
        .expr(intent(TemporalAppendIntents::RecordedAt))
        .column((Te, Entities::EntityKey))
        .expr(intent(TemporalAppendIntents::WriteId))
        .expr(write_ordinal())
        .exprs(values);
    let mut statement = Query::insert();
    statement
        .into_table(qualified(schema, ScopeHistory::Table))
        .columns(
            [
                ScopeHistory::RecordedAt,
                ScopeHistory::EntityKey,
                ScopeHistory::WriteId,
                ScopeHistory::WriteOrdinal,
            ]
            .into_iter()
            .chain(value_columns),
        )
        .select_from(select)?
        .on_conflict(
            OnConflict::columns([ScopeHistory::RecordedAt, ScopeHistory::WriteId, ScopeHistory::WriteOrdinal])
                .do_nothing()
                .to_owned(),
        );
    Ok(statement)
}

/// Add to `with` the Scope rows of `source` ([`scope_history_statement`]), so
/// the statement recording the source's attribute history records its Scope
/// rows as well and they cost no statement of their own. A source holding no
/// Scope entry inserts no row, and the statement keeps one text whatever the
/// source holds.
///
/// The Scope rows read the evolutions the statement's snapshot holds and the
/// Scope rows already recorded, neither of which the other parts of a
/// recording statement write.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the insert cannot be built.
pub(crate) fn with_scope_history(with: &mut WithClause, source: &StagedSource, schema: Option<&DynIden>) -> Result<(), SeaQueryError> {
    with.cte(
        CommonTableExpression::new()
            .table_name(RecordedScope)
            .query(scope_history_statement(source, schema)?)
            .to_owned(),
    );
    Ok(())
}
