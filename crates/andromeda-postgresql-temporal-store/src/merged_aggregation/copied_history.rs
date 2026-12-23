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
use andromeda_ngsi_ld_query::temporal::{
    compiled::CompiledTemporalQuery,
    window::{TemporalWindow, TimeInterval},
};
use andromeda_postgresql_query::{
    history_source::{
        HistoryBranch,
        HistoryOf,
        attribute_rows::attribute_rows,
        axis::{axis_column, axis_window},
    },
    query_names::QueryNames,
    time_interval_predicate::within_interval,
};
use andromeda_postgresql_schema::temporal::{AttributeHistory, TemporalAttributeStreams};
use andromeda_postgresql_seaquery::pg_array::is_any_of;
use andromeda_postgresql_stored_form::{history_entry_values::attribute_value_columns, history_grain::HistoryGrain};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use andromeda_postgresql_temporal_query::{alias::Ah, in_effect_order::placed_on, merged_aggregation::joining_instances};
use andromeda_temporal::{
    merged_parts::{LocalPart, MergedEntity},
    value_keys::KeyInstances,
};
use uuid::Uuid;

/// The staged stream a copied row lands on, alias `ts`.
#[derive(Iden, Clone, Copy)]
#[iden = "ts"]
struct StagedStream;

/// The rows of a branch the staging copies, each condition under [`Ah`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CopiedHistory {
    /// Which rows are copied.
    copied: Condition,
    /// Which of them join the instances of the other parts, before the filters
    /// are read; `None` when none does.
    joining: Option<Condition>,
}

impl CopiedHistory {
    /// What the aggregation `compiled` states reads of the part of `entity` a
    /// branch holds: its rows in the window, and of the attributes `keys`
    /// names, whose value in effect keys the groups, those before it too and the
    /// deletions, which may carry no instant on the axis of the window. `None` when
    /// it reads nothing.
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
                let in_window = axis_window(Ah, window.timeproperty, &window.interval);
                let copied = if keys.is_empty() {
                    in_window
                } else {
                    Condition::any().add(in_window).add(rows_of(keys, window.timeproperty, before_the_end(window)))
                };
                Some(CopiedHistory {
                    copied,
                    joining: Some(joining_instances(compiled, names, entity.narrowing)),
                })
            }
            LocalPart::KeysAlone(instances) => {
                let placed = match instances {
                    KeyInstances::Every => Some(before_the_end(window)),
                    KeyInstances::BeforeTheWindow => window.in_effect_start().map(TimeInterval::Before),
                };
                placed.filter(|_| !keys.is_empty()).map(|placed| CopiedHistory {
                    copied: rows_of(keys, window.timeproperty, placed),
                    joining: None,
                })
            }
        }
    }
}

/// The rows of `attributes` that stand within `interval` on `timeproperty` for the
/// groups they key.
fn rows_of(attributes: Vec<AttributeNameKey>, timeproperty: TimeProp, interval: TimeInterval) -> Condition {
    Condition::all()
        .add(is_any_of(
            Expr::col((Ah, HistoryGrain::AttributeNameKey)),
            attributes.into_iter().map(AttributeNameKey::get),
        ))
        .add(within_interval(&placed_on(Ah, axis_column(timeproperty)), &interval))
}

/// Every instant before `window` ends: a value set later is in effect at none
/// of its instants.
fn before_the_end(window: TemporalWindow) -> TimeInterval {
    window
        .interval
        .closing()
        .map_or(TimeInterval::Unbounded, |closing| TimeInterval::Before(*closing))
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

/// Copy the rows `history` names of `entity_id` from the branch `snapshot`
/// names, each onto the staged stream of its grain. Those that join no other
/// part take the write identity `apart`.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the statement cannot be assembled.
pub(crate) fn copy_history(snapshot: Option<&DynIden>, entity_id: &Identifier, history: CopiedHistory, apart: Uuid) -> Result<InsertStatement, SeaQueryError> {
    let CopiedHistory { copied, joining } = history;
    let write_id = joining.map_or_else(
        || Expr::val(apart),
        |joining| Expr::case(joining, Expr::col((Ah, AttributeHistory::WriteId))).finally(Expr::val(apart)).into(),
    );
    let mut select = Query::select();
    select
        .expr(Expr::col((Ah, AttributeHistory::RecordedAt)))
        .expr(write_id)
        .expr(Expr::col((StagedStream, TemporalAttributeStreams::StreamKey)))
        .expr(Expr::col((Ah, AttributeHistory::WriteOrdinal)))
        .exprs(attribute_value_columns().map(|column| Expr::col((Ah, column))))
        .from(attribute_rows(&source_branch(snapshot), &HistoryOf::Entity(Expr::val(entity_id.as_str())), Ah))
        .join(
            JoinType::Join,
            temporary(TemporalAttributeStreams::Table).alias(StagedStream),
            Condition::all()
                .add(Expr::col((StagedStream, TemporalAttributeStreams::AttributeNameKey)).equals((Ah, HistoryGrain::AttributeNameKey)))
                .add(Expr::col((StagedStream, TemporalAttributeStreams::DatasetKey)).equals((Ah, HistoryGrain::DatasetKey))),
        )
        .cond_where(copied);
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
        .select_from(select)?;
    Ok(insert.take())
}

#[cfg(test)]
mod tests;
