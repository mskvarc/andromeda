//! Copying the part of an entity's history a branch holds into the staging.
//!
//! The copy is of the branch's history source, so the live branch's queued
//! entries come beside its recorded rows. A row that joins the instances of the
//! other parts keeps the identity of the write it was recorded by. Every other
//! row is read for the groups it keys or for the instant the periods are laid
//! from, and takes the identity of the write the staging keeps for those, which
//! tells the two apart in every statement after this one.

use crate::merged_aggregation::staging_statements::{LiveSchema, temporary};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, window::TimeInterval};
use andromeda_postgresql_query::history_source::{HistoryBranch, HistoryOf, attribute_rows::attribute_rows, axis::axis_window};
use andromeda_postgresql_schema::temporal::{AttributeHistory, TemporalAttributeStreams};
use andromeda_postgresql_seaquery::boolean_test::boolean_test;
use andromeda_postgresql_stored_form::{history_entry_values::attribute_value_columns, history_grain::HistoryGrain};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use andromeda_postgresql_temporal_query::{alias::Ah, key_history::instances_in_force};
use andromeda_temporal::{merged_parts::LocalPart, value_keys::KeyInstances};
use sea_query::{
    Condition,
    DynIden,
    Expr,
    ExprTrait,
    Iden,
    InsertStatement,
    IntoIden,
    JoinType,
    Query,
    SelectStatement,
    SimpleExpr,
    TableRef,
    UnionType,
    error::Error as SeaQueryError,
};
use uuid::Uuid;

/// The staged stream a copied row lands on, alias `ts`.
#[derive(Iden, Clone, Copy)]
#[iden = "ts"]
struct StagedStream;

/// The rows of a branch the staging copies.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CopiedHistory {
    /// The rows of the window, and beside them the instances that key the groups
    /// from outside it; `None` when nothing does.
    Part(CopiedPart, Option<CopiedKeys>),
    /// The instances that key the groups alone.
    KeysAlone(CopiedKeys),
}

/// The rows of the window a branch holds, each condition under [`Ah`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CopiedPart {
    /// Which rows are in the window.
    in_window: Condition,
    /// Which of them join the instances of the other parts, before the filters
    /// are read.
    joining: Condition,
}

/// The instances of the attributes whose value in effect keys the groups.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CopiedKeys {
    /// The attributes.
    attributes: Vec<AttributeNameKey>,
    /// The Temporal Property they are in effect on.
    timeproperty: TimeProp,
    /// The time they are in effect in.
    interval: TimeInterval,
}

impl CopiedHistory {
    /// What the aggregation `compiled` states reads of a part a branch holds that
    /// is in the merged entity as `local` says: its rows in the window, of which
    /// `joining` admits those that join the other parts, and of the attributes
    /// `keys` names, whose value in effect keys the groups, those in effect as it
    /// opens and the deletions, which may carry no instant on the axis of the
    /// window. `None` when it reads nothing.
    #[must_use]
    pub(crate) fn of(local: LocalPart, joining: Condition, compiled: &CompiledTemporalQuery, keys: Vec<AttributeNameKey>) -> Option<CopiedHistory> {
        let window = compiled.window;
        let in_effect = |interval| {
            (!keys.is_empty()).then_some(CopiedKeys {
                attributes: keys,
                timeproperty: window.timeproperty,
                interval,
            })
        };
        match local {
            LocalPart::Excluded => None,
            LocalPart::Included => {
                let part = CopiedPart {
                    in_window: axis_window(Ah, window.timeproperty, &window.interval),
                    joining,
                };
                // Every row lies in a window without bounds.
                let keys = if window.interval.is_bounded() { in_effect(window.interval) } else { None };
                Some(CopiedHistory::Part(part, keys))
            }
            LocalPart::KeysAlone(instances) => {
                let interval = match instances {
                    KeyInstances::Every => window.interval,
                    // The instances of the window are the ones the response shows.
                    KeyInstances::BeforeTheWindow => {
                        let opening = window.in_effect_start()?;
                        TimeInterval::Between { from: opening, to: opening }
                    }
                };
                in_effect(interval).map(CopiedHistory::KeysAlone)
            }
        }
    }
}

/// The branch `snapshot` names, `None` for the live one, whose relations the
/// staging shadows the unqualified names of.
pub(crate) fn source_branch(snapshot: Option<&DynIden>) -> HistoryBranch {
    match snapshot {
        None => HistoryBranch::live_in(LiveSchema.into_iden()),
        // clone: the branch owns the name its statements spell
        Some(schema) => HistoryBranch::recorded_in(schema.clone()),
    }
}

/// The instances `keys` names of the history `of` names in `branch`, set apart
/// under the write identity `apart`.
fn key_rows(branch: &HistoryBranch, of: &HistoryOf, keys: CopiedKeys, apart: Uuid) -> SelectStatement {
    let CopiedKeys {
        attributes,
        timeproperty,
        interval,
    } = keys;
    let in_force = instances_in_force(branch, of, attributes, timeproperty, &interval);
    onto_staged_streams(TableRef::SubQuery(Box::new(in_force), Ah.into_iden()), Expr::val(apart))
}

/// The columns of the staged history of the rows `source` reads under [`Ah`],
/// each on the staged stream of its grain and of the write `write_id`.
fn onto_staged_streams(source: TableRef, write_id: SimpleExpr) -> SelectStatement {
    let mut rows = Query::select();
    rows.expr(Expr::col((Ah, AttributeHistory::RecordedAt)))
        .expr(write_id)
        .expr(Expr::col((StagedStream, TemporalAttributeStreams::StreamKey)))
        .expr(Expr::col((Ah, AttributeHistory::WriteOrdinal)))
        .exprs(attribute_value_columns().map(|column| Expr::col((Ah, column))))
        .from(source)
        .join(
            JoinType::Join,
            temporary(TemporalAttributeStreams::Table).alias(StagedStream),
            Condition::all()
                .add(Expr::col((StagedStream, TemporalAttributeStreams::AttributeNameKey)).equals((Ah, HistoryGrain::AttributeNameKey)))
                .add(Expr::col((StagedStream, TemporalAttributeStreams::DatasetKey)).equals((Ah, HistoryGrain::DatasetKey))),
        );
    rows
}

/// Copy the rows `history` names of `entity_id` from the branch `snapshot`
/// names, each onto the staged stream of its grain. Those that join no other
/// part take the write identity `apart`.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the statement cannot be assembled.
pub(crate) fn copy_history(snapshot: Option<&DynIden>, entity_id: &Identifier, history: CopiedHistory, apart: Uuid) -> Result<InsertStatement, SeaQueryError> {
    let branch = source_branch(snapshot);
    let of = HistoryOf::Entity(Expr::val(entity_id.as_str()));
    let rows = match history {
        CopiedHistory::Part(CopiedPart { in_window, joining }, keys) => {
            let write_id = Expr::case(joining, Expr::col((Ah, AttributeHistory::WriteId))).finally(Expr::val(apart));
            let mut rows = onto_staged_streams(attribute_rows(&branch, &of, Ah), write_id.into());
            rows.cond_where(in_window.clone()); // clone: the keys leave out the rows the part is copied with
            if let Some(keys) = keys {
                let mut beside = key_rows(&branch, &of, keys, apart);
                beside.and_where(boolean_test(SimpleExpr::from(in_window)).not());
                rows.union(UnionType::All, beside);
            }
            rows
        }
        CopiedHistory::KeysAlone(keys) => key_rows(&branch, &of, keys, apart),
    };
    let mut insert = Query::insert();
    insert
        .into_table(temporary(AttributeHistory::Table))
        .columns(
            [
                AttributeHistory::RecordedAt,
                AttributeHistory::WriteId,
                AttributeHistory::StreamKey,
                AttributeHistory::WriteOrdinal,
            ]
            .into_iter()
            .chain(attribute_value_columns()),
        )
        .select_from(rows)?;
    Ok(insert.take())
}

#[cfg(test)]
mod tests;
