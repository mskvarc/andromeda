//! The instance claims and the Scope rows an application records from the
//! entries of its source.
//!
//! A client-supplied `instanceId` (clause 4.5.7) names one instance of an
//! attribute across every `datasetId`, so its entries first read the history
//! rows they replace, release the claims those held and stake their own; a
//! Scope entry is recorded under its write identity (clause 4.18).

use crate::intent_application::{
    intent_source::{E, StagedSource, entry, entry_kind_in, intent, intent_entity_key, write_ordinal},
    recorded_entries::{entries_with_evolution, recorded_attribute_entries},
    scope_judgement::recorded_scope_entry,
};
use andromeda_postgresql_schema::{
    current::Entities,
    queue::TemporalAppendIntents,
    temporal::{AttributeHistory, AttributeHistoryInstanceClaims, ScopeHistory, TemporalAttributeStreams},
    temporal_intent::TemporalEntry,
};
use andromeda_postgresql_seaquery::branch::qualified;
use andromeda_postgresql_stored_form::history_entry_values::scope_entry_values;
use andromeda_postgresql_stored_values::temporal_entry_kind::TemporalEntryKind;
use andromeda_postgresql_temporal_query::alias::Te;
use sea_query::{
    CommonTableExpression,
    DeleteStatement,
    DynIden,
    Expr,
    ExprTrait,
    Iden,
    InsertStatement,
    OnConflict,
    Query,
    SelectStatement,
    SimpleExpr,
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

/// The attribute entries the application records that carry a
/// client-supplied `instanceId`.
fn verbatim_entries(source: &StagedSource<'_>, schema: Option<&DynIden>) -> SelectStatement {
    let mut select = recorded_attribute_entries(source, schema);
    select.and_where(entry(TemporalEntry::VerbatimInstanceId).is_not_null());
    select
}

/// The history rows the entries replace, by stream, write clock and
/// `instanceId`: a client that supplied its own `instanceId` (clause 4.5.7)
/// names one instance of the attribute across every `datasetId`, so the row
/// holding it on any sibling stream goes first.
pub(crate) fn replaced_instances_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> SelectStatement {
    let mut replaced = verbatim_entries(source, schema);
    replaced
        .column((AttributeHistory::Table, AttributeHistory::StreamKey))
        .column((AttributeHistory::Table, AttributeHistory::RecordedAt))
        .column((AttributeHistory::Table, AttributeHistory::VerbatimInstanceId))
        .from_as(qualified(schema, TemporalAttributeStreams::Table), S2)
        .from(qualified(schema, AttributeHistory::Table))
        .and_where(Expr::col((S2, TemporalAttributeStreams::EntityKey)).eq(intent_entity_key(schema)))
        .and_where(Expr::col((S2, TemporalAttributeStreams::AttributeNameKey)).equals((E, TemporalEntry::AttributeNameKey)))
        .and_where(Expr::col((AttributeHistory::Table, AttributeHistory::StreamKey)).equals((S2, TemporalAttributeStreams::StreamKey)))
        .and_where(Expr::col((AttributeHistory::Table, AttributeHistory::VerbatimInstanceId)).equals((E, TemporalEntry::VerbatimInstanceId)));
    replaced
}

/// Release the instance claims the entries are about to stake again,
/// so a replacement is not refused as a conflict with the instance it
/// replaces.
pub(crate) fn released_claims_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> DeleteStatement {
    let mut released = verbatim_entries(source, schema);
    released
        .expr(Expr::val(1))
        .and_where(Expr::col((AttributeHistoryInstanceClaims::Table, AttributeHistoryInstanceClaims::EntityKey)).eq(intent_entity_key(schema)))
        .and_where(
            Expr::col((AttributeHistoryInstanceClaims::Table, AttributeHistoryInstanceClaims::AttributeNameKey)).equals((E, TemporalEntry::AttributeNameKey)),
        )
        .and_where(
            Expr::col((AttributeHistoryInstanceClaims::Table, AttributeHistoryInstanceClaims::VerbatimInstanceId))
                .equals((E, TemporalEntry::VerbatimInstanceId)),
        );
    Query::delete()
        .from_table(qualified(schema, AttributeHistoryInstanceClaims::Table))
        .and_where(Expr::exists(released))
        .to_owned()
}

/// Stake a claim on every `(entity, attribute, instanceId)` the entries
/// carry; the claims' primary key refuses two instances of one attribute
/// naming one `instanceId`, within the source or against another writer, so
/// the insert carries no `ON CONFLICT`.
pub(crate) fn claims_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> Result<InsertStatement, SeaQueryError> {
    let mut select = verbatim_entries(source, schema);
    select
        .column((Te, Entities::EntityKey))
        .expr(entry(TemporalEntry::AttributeNameKey))
        .expr(entry(TemporalEntry::VerbatimInstanceId));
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
/// assertions alike.
fn scope_entries(source: &StagedSource<'_>, schema: Option<&DynIden>) -> SelectStatement {
    entries_with_evolution(
        source,
        schema,
        entry_kind_in(&[TemporalEntryKind::Scope.code(), TemporalEntryKind::ScopeAssertion.code()]),
    )
}

/// The `scope_history` row of every Scope entry the application records
/// (clause 4.18), with the values a temporal read of the live branch projects
/// from the entry while it is still queued: every event, and every assertion
/// of a Scope not already in force at its write.
///
/// The conflict target is the write identity, which is what names a Scope
/// row: clause 4.5.6 gives the temporal Scope no `instanceId`. An entry
/// recorded once is never recorded twice.
pub(crate) fn scope_history_statement(source: &StagedSource<'_>, schema: Option<&DynIden>) -> Result<InsertStatement, SeaQueryError> {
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
pub(crate) fn with_scope_history(with: &mut WithClause, source: &StagedSource<'_>, schema: Option<&DynIden>) -> Result<(), SeaQueryError> {
    with.cte(
        CommonTableExpression::new()
            .table_name(RecordedScope)
            .query(scope_history_statement(source, schema)?)
            .to_owned(),
    );
    Ok(())
}
