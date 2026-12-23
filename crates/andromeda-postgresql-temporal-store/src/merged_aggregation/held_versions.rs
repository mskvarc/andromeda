//! Finding the staged local rows an answered instance may be, and taking out
//! the ones it stands in place of.
//!
//! An answered instance that carries an `instanceId` is a version of the row
//! holding the same one, and the two instants that order versions are all that
//! is read of it. One without is told by what it holds, so the rows of its
//! Attribute at its moment are read whole. Either way no more rows are read than
//! the answers hold or share a moment with, whatever the length of the history
//! held here and however many Attributes it holds at that moment.
//!
//! The looked-for values are read from an unnested array, which PostgreSQL
//! hashes once for the statement: the staged rows carry no statistics, and
//! comparing each of them with every value would cost their product.

use crate::{
    error::TemporalStoreError,
    history_row_decode::{DecodedHistoryRow, decode_attribute_name, decode_history_row},
    history_row_identity::{decode_instance_identity, nullable_instant},
    merged_aggregation::staging_statements::{temporary, temporary_schema},
    repo::TemporalRepository,
    sought_rows::{SoughtMoments, identity_conditions, moment_conditions, version_rows},
    stored_history_error::{HistoryColumn, HistoryTable},
};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    identifier::Identifier,
    instance_identity::InstanceIdentity,
    reference::NgsiLdReference,
    time_prop::TimeProp,
};
use andromeda_postgresql_attribute_instance::name_keys::{HeldKeys, KeyNames};
use andromeda_postgresql_query::history_source::{HistoryBranch, HistoryOf, attribute_rows::attribute_rows, axis::axis_order};
use andromeda_postgresql_schema::{name_dictionary::AttributeNames, temporal::AttributeHistory};
use andromeda_postgresql_seaquery::{
    pg_type::PostgresType,
    statement::Statement,
    unnest::{UnnestAliased, UnnestColumn, unnest_call, unnest_of},
};
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use andromeda_postgresql_stored_values::resolved_names::ResolvedNames;
use andromeda_postgresql_temporal_query::{alias::Ah, history::history_rows};
use andromeda_temporal::{
    error::TemporalError,
    merged_instances::{
        SoughtInstances,
        held_instance::{HeldInstance, InstanceRole},
    },
};
use chrono::{DateTime, Utc};
use sea_query::{Condition, DeleteStatement, Expr, ExprTrait, Iden, Query, SelectStatement, SimpleExpr, UpdateStatement};
use sqlx::{PgConnection, Row, postgres::PgRow};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// The table every row read here comes from.
const TABLE: HistoryTable = HistoryTable::AttributeHistory;

/// The `UNNEST` source of the rows a statement names, alias `named`.
#[derive(Iden, Clone, Copy)]
#[iden = "named"]
struct NamedRows;

/// What names one staged row: its write, its place in the write, and the write
/// clock, which tells apart the rows staged under the one write that keeps the
/// rows no other part is joined by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct StagedRow {
    /// Its write clock.
    recorded_at: DateTime<Utc>,
    /// Its write.
    write_id: Uuid,
    /// Its place in the write.
    write_ordinal: i32,
}

impl StagedRow {
    /// The columns that name a row, with the array types they are bound as.
    const COLUMNS: [(AttributeHistory, PostgresType); 3] = [
        (AttributeHistory::RecordedAt, PostgresType::TimestamptzArray),
        (AttributeHistory::WriteId, PostgresType::UuidArray),
        (AttributeHistory::WriteOrdinal, PostgresType::IntegerArray),
    ];

    /// The name of `row`.
    pub(super) fn of(row: &PgRow) -> Result<StagedRow, TemporalStoreError> {
        Ok(StagedRow {
            recorded_at: row.try_get("recorded_at")?,
            write_id: row.try_get("write_id")?,
            write_ordinal: row.try_get("write_ordinal")?,
        })
    }

    /// What an aggregate reads the row for, where the rows it does not
    /// aggregate are staged under the write `apart`.
    fn role(self, apart: Uuid) -> InstanceRole {
        if self.write_id == apart {
            InstanceRole::KeyAlone
        } else {
            InstanceRole::Aggregated
        }
    }
}

/// The staged history of `entity_id`.
pub(super) fn staged_history(entity_id: &Identifier) -> (HistoryBranch, HistoryOf) {
    (HistoryBranch::recorded_in(temporary_schema()), HistoryOf::Entity(Expr::val(entity_id.as_str())))
}

/// Whether `column` holds one of `values`, an array.
fn is_among(column: SimpleExpr, values: SimpleExpr) -> SimpleExpr {
    column.in_subquery(Query::select().expr(SimpleExpr::from(unnest_of(values))).take())
}

/// The staged rows of `entity_id` that hold one of `identities` as their
/// `instanceId`, with what orders the versions of an instance.
pub(super) fn versions_held(entity_id: &Identifier, identities: Vec<InstanceIdentity>) -> SelectStatement {
    let (mut generated, mut verbatim) = (Vec::new(), Vec::new());
    for identity in identities {
        match identity {
            InstanceIdentity::Generated(uuid) => generated.push(uuid),
            InstanceIdentity::Verbatim(identifier) => verbatim.push(identifier.to_string()),
        }
    }
    let mut named = Condition::any();
    if !generated.is_empty() {
        named = named.add(is_among(Expr::col((Ah, AttributeHistory::GeneratedInstanceId)), Expr::val(generated)));
    }
    if !verbatim.is_empty() {
        named = named.add(is_among(Expr::col((Ah, AttributeHistory::VerbatimInstanceId)), Expr::val(verbatim)));
    }
    let (branch, of) = staged_history(entity_id);
    Query::select()
        .columns(StagedRow::COLUMNS.map(|(column, _)| (Ah, column)))
        .expr_as(Expr::col((An, AttributeNames::Name)), Alias::new("attribute_name"))
        .columns(
            [
                AttributeHistory::ObservedAt,
                AttributeHistory::ModifiedAt,
                AttributeHistory::GeneratedInstanceId,
                AttributeHistory::VerbatimInstanceId,
            ]
            .map(|column| (Ah, column)),
        )
        .from(attribute_rows(&branch, &of, Ah))
        .join_as(
            JoinType::Join,
            AttributeNames::Table,
            An,
            Expr::col((An, AttributeNames::AttributeNameKey)).equals((Ah, HistoryGrain::AttributeNameKey)),
        )
        .cond_where(named)
        .take()
}

/// Whether the Attribute of a row and `instant` are one of `moments`.
fn is_of_a_moment(instant: SimpleExpr, SoughtMoments { attributes, instants }: SoughtMoments) -> SimpleExpr {
    let moments = Query::select()
        .expr(SimpleExpr::from(unnest_of(Expr::val(attributes))))
        .expr(SimpleExpr::from(unnest_of(Expr::val(instants))))
        .take();
    Expr::tuple([Expr::col((Ah, HistoryGrain::AttributeNameKey)), instant]).in_subquery(moments)
}

/// The staged rows of `entity_id` an instance dated as one of `dated` may be,
/// whole, their Attributes read by `keys`; `None` where it can be none.
pub(super) fn moments_held(
    entity_id: &Identifier,
    dated: &HashMap<AttributeName, HashSet<(TimeProp, DateTime<Utc>)>>,
    keys: &ResolvedNames<AttributeName>,
) -> Option<SelectStatement> {
    let (branch, of) = staged_history(entity_id);
    let conditions = moment_conditions(dated, keys, is_of_a_moment);
    (!conditions.is_empty()).then(|| history_rows(&branch, &of, any_of(conditions)))
}

/// Whether one of `conditions` holds.
fn any_of(conditions: Vec<Condition>) -> Condition {
    conditions.into_iter().fold(Condition::any(), Condition::add)
}

/// The rows `named` as a set the columns of [`StagedRow::COLUMNS`] are looked up
/// in, and the array columns it is unnested from.
fn rows_named(named: &[StagedRow]) -> (SelectStatement, [UnnestColumn; 3]) {
    let columns = StagedRow::COLUMNS.map(|(column, array_type)| UnnestColumn::new(column, array_type));
    let [recorded_at, write_id, write_ordinal] = &columns;
    let rows = Query::select()
        .columns(StagedRow::COLUMNS.map(|(column, _)| (NamedRows, column)))
        .from_function(
            unnest_call([
                (recorded_at, Expr::val(named.iter().map(|row| row.recorded_at).collect::<Vec<_>>())),
                (write_id, Expr::val(named.iter().map(|row| row.write_id).collect::<Vec<_>>())),
                (write_ordinal, Expr::val(named.iter().map(|row| row.write_ordinal).collect::<Vec<_>>())),
            ]),
            NamedRows,
        )
        .take();
    (rows, columns)
}

/// The columns that name a staged row.
fn row_name() -> SimpleExpr {
    Expr::tuple(StagedRow::COLUMNS.map(|(column, _)| SimpleExpr::from(Expr::col(column))))
}

/// Take the staged rows `displaced` out.
pub(super) fn take_out(displaced: &[StagedRow]) -> UnnestAliased<DeleteStatement> {
    let (rows, columns) = rows_named(displaced);
    let statement = Query::delete()
        .from_table(temporary(AttributeHistory::Table))
        .and_where(row_name().in_subquery(rows))
        .take();
    UnnestAliased::new(statement).with_columns(NamedRows, &columns)
}

/// Give the staged rows `left_out` the write identity `apart`.
pub(super) fn set_apart(left_out: &[StagedRow], apart: SimpleExpr) -> UnnestAliased<UpdateStatement> {
    let (rows, columns) = rows_named(left_out);
    let statement = Query::update()
        .table(temporary(AttributeHistory::Table))
        .value(AttributeHistory::WriteId, apart)
        .and_where(row_name().in_subquery(rows))
        .take();
    UnnestAliased::new(statement).with_columns(NamedRows, &columns)
}

impl TemporalRepository {
    /// The staged rows of `entity_id` that `sought` looks for, each beside the
    /// instance it holds, whose role is told by the write `apart`.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a statement or a dictionary lookup fails,
    /// or a row does not read back.
    pub(super) async fn held_among_staged(
        &self,
        tx: &mut PgConnection,
        entity_id: &Identifier,
        sought: SoughtInstances,
        apart: Uuid,
    ) -> Result<(Vec<StagedRow>, Vec<HeldInstance>), TemporalError> {
        let SoughtInstances { identities, dated } = sought;
        let mut rows = Vec::new();
        let mut held = Vec::new();
        // clone: the dictionary is asked for the names the instances stay keyed by
        let attributes: Vec<AttributeName> = dated.keys().cloned().collect();
        let keys = if attributes.is_empty() {
            ResolvedNames::default()
        } else {
            self.attribute_names.lookup_on(&mut *tx, &attributes).await.map_err(TemporalStoreError::from)?
        };
        if let Some(moments) = moments_held(entity_id, &dated, &keys) {
            let read = moments.to_query().fetch_all(&mut *tx).await.map_err(TemporalStoreError::from)?;
            for row in &read {
                rows.push(StagedRow::of(row)?);
            }
            let decoded = read.iter().map(decode_history_row).collect::<Result<Vec<_>, _>>()?;
            let names = self.names_behind(tx, &decoded).await?;
            for (row, decoded) in rows.iter().zip(decoded) {
                held.push(HeldInstance::whole(decoded.assemble(&names)?.row, row.role(apart))?);
            }
        }
        if !identities.is_empty() {
            let read_whole: HashSet<StagedRow> = rows.iter().copied().collect();
            let read = versions_held(entity_id, identities)
                .to_query()
                .fetch_all(tx)
                .await
                .map_err(TemporalStoreError::from)?;
            for row in &read {
                let staged = StagedRow::of(row)?;
                if read_whole.contains(&staged) {
                    continue;
                }
                rows.push(staged);
                held.push(HeldInstance::version(
                    decode_attribute_name(row)?,
                    staged.role(apart),
                    decode_instance_identity(row, TABLE)?,
                    nullable_instant(row, HistoryColumn::ObservedAt)?,
                    nullable_instant(row, HistoryColumn::ModifiedAt)?,
                )?);
            }
        }
        Ok((rows, held))
    }

    /// The names of every key `decoded` holds, read in the transaction of `tx`.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError`] when a dictionary cannot be read.
    pub(super) async fn names_behind(&self, tx: &mut PgConnection, decoded: &[DecodedHistoryRow]) -> Result<KeyNames, TemporalStoreError> {
        let mut held = HeldKeys::default();
        for row in decoded {
            row.collect_keys(&mut held);
        }
        let held = held.distinct();
        let attributes = self.attribute_names.names_of_on(&mut *tx, &held.attributes).await?;
        let types = self.entity_type_names.names_of_on(tx, &held.types).await?;
        Ok(KeyNames::from_pairs(
            attributes,
            types.iter().map(|(key, name)| (*key, NgsiLdReference::from(name))),
        ))
    }
}

#[cfg(test)]
mod tests;
