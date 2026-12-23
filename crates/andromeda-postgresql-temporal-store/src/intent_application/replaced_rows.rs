//! Removing the attribute history rows an application's entries replace.
//!
//! An entry whose write supplied an `instanceId` that history already holds
//! (clause 4.5.7) replaces that row. The row may sit in a converted chunk, and
//! TimescaleDB narrows the compressed batches an `UPDATE` or `DELETE`
//! decompresses only by bound values on the segmenting column and on the order
//! column's min/max summary; a delete correlated to the entries would have it
//! decompress every batch of every converted chunk. So the rows are found by a
//! read, which the streams and the identifiers narrow through the compressed
//! segment index, and removed by a delete for each identifier column they hold
//! their `instanceId` in, which binds their streams, the span of their instants
//! and each stream's replaced `instanceId`. An `instanceId` names one instance
//! of its stream, so the delete removes every row holding it there.

use crate::{
    decompression_allowance::allow_confined_decompression,
    error::TemporalStoreError,
    history_row_identity::decode_instance_identity,
    stored_history_error::HistoryTable,
    stored_instance_columns::{generated_instance_id, verbatim_instance_id},
};
use andromeda_ngsi_ld_lexicon::instance_identity::InstanceIdentity;
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{
    branch::qualified,
    pg_array::is_any_of,
    pg_type::PostgresType,
    statement::Statement,
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use chrono::{DateTime, Utc};
use sea_query::{DeleteStatement, DynIden, Expr, ExprTrait, Iden, Query, SimpleExpr};
use sqlx::{PgConnection, Row, postgres::PgRow};
use uuid::Uuid;

/// The columns the read of the replaced rows projects, in this order: the
/// stream and write clock the delete is confined by, and the two identifier
/// columns, one of which names the instance.
pub(crate) const REPLACED_ROW_COLUMNS: [AttributeHistory; 4] = [
    AttributeHistory::StreamKey,
    AttributeHistory::RecordedAt,
    AttributeHistory::GeneratedInstanceId,
    AttributeHistory::VerbatimInstanceId,
];

/// The `UNNEST` source of the replaced instances.
#[derive(Iden, Clone, Copy)]
#[iden = "replaced"]
struct Replaced;

/// One history row a replacement removes: its stream, its write clock and
/// the `instanceId` it holds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ReplacedRow {
    /// The stream the row is segmented by.
    stream_key: i64,
    /// The row's write clock, which confines the delete to the chunks and
    /// batches whose span holds it.
    recorded_at: DateTime<Utc>,
    /// The `instanceId` the row holds.
    instance: InstanceIdentity,
}

impl ReplacedRow {
    /// Decode one row of the read, which projects [`REPLACED_ROW_COLUMNS`].
    fn of(row: &PgRow) -> Result<ReplacedRow, TemporalStoreError> {
        Ok(ReplacedRow {
            stream_key: row.try_get(0)?,
            recorded_at: row.try_get(1)?,
            instance: decode_instance_identity(row, HistoryTable::AttributeHistory)?,
        })
    }
}

/// The rows of a replacement holding their `instanceId` in one column.
struct ReplacedInColumn {
    /// The column.
    column: AttributeHistory,
    /// The array type the identifiers are bound as.
    array_type: PostgresType,
    /// The identifiers, one for each of `rows`.
    identifiers: SimpleExpr,
    /// The stream and write clock of each row.
    rows: Vec<(i64, DateTime<Utc>)>,
}

impl ReplacedInColumn {
    /// The delete of exactly these rows.
    fn delete_statement(self, schema: Option<&DynIden>) -> UnnestAliased<DeleteStatement> {
        let columns = [
            UnnestColumn::new(AttributeHistory::StreamKey, PostgresType::BigintArray),
            UnnestColumn::new(self.column, self.array_type),
        ];
        let streams = || self.rows.iter().map(|(stream_key, _)| *stream_key).collect::<Vec<i64>>();
        let recorded_at = || self.rows.iter().map(|(_, recorded_at)| *recorded_at);
        let mut statement = Query::delete().from_table(qualified(schema, AttributeHistory::Table)).to_owned();
        statement.and_where(is_any_of(Expr::col(AttributeHistory::StreamKey), streams()));
        if let (Some(earliest), Some(latest)) = (recorded_at().min(), recorded_at().max()) {
            statement
                .and_where(Expr::col(AttributeHistory::RecordedAt).gte(earliest))
                .and_where(Expr::col(AttributeHistory::RecordedAt).lte(latest));
        }
        let instances = Query::select()
            .column((Replaced, AttributeHistory::StreamKey))
            .column((Replaced, self.column))
            .from_function(unnest_call([(&columns[0], Expr::val(streams())), (&columns[1], self.identifiers)]), Replaced)
            .to_owned();
        statement.and_where(Expr::tuple([Expr::col(AttributeHistory::StreamKey), Expr::col(self.column)]).in_subquery(instances));
        UnnestAliased::new(statement).with_columns(Replaced, &columns)
    }
}

/// The deletes of exactly `rows`, one for each identifier column that names
/// any of them.
fn delete_statements(schema: Option<&DynIden>, rows: &[ReplacedRow]) -> Vec<UnnestAliased<DeleteStatement>> {
    let (generated, generated_rows): (Vec<Uuid>, Vec<_>) = rows
        .iter()
        .filter_map(|row| generated_instance_id(&row.instance).map(|uuid| (uuid, (row.stream_key, row.recorded_at))))
        .unzip();
    let (verbatim, verbatim_rows): (Vec<String>, Vec<_>) = rows
        .iter()
        .filter_map(|row| verbatim_instance_id(&row.instance).map(|text| (String::from(text), (row.stream_key, row.recorded_at))))
        .unzip();
    [
        ReplacedInColumn {
            column: AttributeHistory::GeneratedInstanceId,
            array_type: PostgresType::UuidArray,
            identifiers: Expr::val(generated),
            rows: generated_rows,
        },
        ReplacedInColumn {
            column: AttributeHistory::VerbatimInstanceId,
            array_type: PostgresType::TextArray,
            identifiers: Expr::val(verbatim),
            rows: verbatim_rows,
        },
    ]
    .into_iter()
    .filter(|replaced| !replaced.rows.is_empty())
    .map(|replaced| replaced.delete_statement(schema))
    .collect()
}

/// Remove the rows the read `rows` returned from attribute history, returning
/// the streams they were removed from, each once.
///
/// A replaced row's batch is decompressed whole, so the transaction lifts the
/// decompression limit before the deletes: the bound values already confine
/// them to the batches holding the replaced rows.
///
/// # Errors
///
/// Returns [`TemporalStoreError::Database`] when a statement fails and
/// [`TemporalStoreError::StoredHistory`] when a row holds no identifier that
/// reads back.
pub(crate) async fn remove_replaced(connection: &mut PgConnection, schema: Option<&DynIden>, rows: &[PgRow]) -> Result<Vec<i64>, TemporalStoreError> {
    let replaced = rows.iter().map(ReplacedRow::of).collect::<Result<Vec<ReplacedRow>, TemporalStoreError>>()?;
    if replaced.is_empty() {
        return Ok(Vec::new());
    }
    allow_confined_decompression(connection).await?;
    for statement in delete_statements(schema, &replaced) {
        statement.to_query().execute(&mut *connection).await?;
    }
    Ok(replaced_streams(&replaced))
}

/// The streams `rows` sit on, each once, in ascending order.
fn replaced_streams(rows: &[ReplacedRow]) -> Vec<i64> {
    let mut streams: Vec<i64> = rows.iter().map(|row| row.stream_key).collect();
    streams.sort_unstable();
    streams.dedup();
    streams
}

#[cfg(test)]
mod tests {
    use crate::intent_application::replaced_rows::{ReplacedRow, delete_statements, replaced_streams};
    use andromeda_ngsi_ld_lexicon::{instance_identity::InstanceIdentity, time::date_time::NgsiLdDateTime};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, DynIden, IntoIden};
    use std::iter;

    /// The row of `instance_id` on the stream `stream_key`, recorded at
    /// `recorded_at`.
    fn row(stream_key: i64, recorded_at: &str, instance_id: &str) -> ReplacedRow {
        ReplacedRow {
            stream_key,
            recorded_at: recorded_at.parse::<NgsiLdDateTime>().expect("valid instant").get(),
            instance: InstanceIdentity::from_identifier(instance_id.parse().expect("a valid identifier")),
        }
    }

    /// Two rows under identifiers a client chose.
    fn chosen() -> [ReplacedRow; 2] {
        [
            row(11, "2026-05-02T00:00:00Z", "urn:x:instance:a"),
            row(12, "2026-04-01T00:00:00Z", "urn:x:instance:b"),
        ]
    }

    /// A row under an identifier in the form the broker mints.
    fn minted() -> ReplacedRow {
        row(
            13,
            "2026-06-03T00:00:00Z",
            "urn:ngsi-ld:attribute:instance:01a2a2f4-f7b0-71b1-8b9f-b30b42b54851",
        )
    }

    /// The streams and the span of instants confine the converted batches the
    /// delete decompresses; each stream's `instanceId` names the row, which
    /// the stream-led index over its column finds in a rowstore chunk.
    #[test]
    fn a_replaced_instance_is_removed_by_its_stream_its_instant_span_and_its_instance_id() {
        let Ok([statement]) = <[_; 1]>::try_from(delete_statements(None, &chosen())) else {
            panic!("one column names both rows");
        };
        assert_statement_snapshot!(
            "replaced-rows-a-replaced-instance-is-removed-by-its-stream-its-instant-span-and-its-instance-id",
            statement
        );
    }

    /// A row holds its `instanceId` in one column alone, so the rows of each
    /// column are removed by a delete of their own, confined to their own
    /// streams and instants.
    #[test]
    fn the_rows_under_a_minted_identifier_are_removed_by_the_uuid_they_hold() {
        let rows: Vec<ReplacedRow> = chosen().into_iter().chain(iter::once(minted())).collect();
        let Ok([generated, verbatim]) = <[_; 2]>::try_from(delete_statements(None, &rows)) else {
            panic!("each column names a row");
        };
        assert_statement_snapshot!(
            "replaced-rows-the-rows-under-a-minted-identifier-are-removed-by-the-uuid-they-hold-1",
            generated
        );
        assert_statement_snapshot!("replaced-rows-the-rows-under-a-minted-identifier-are-removed-by-the-uuid-they-hold-2", verbatim);
    }

    #[test]
    fn each_stream_a_replacement_removed_rows_from_is_named_once() {
        let [first, second] = chosen();
        assert_eq!(replaced_streams(&[second, first.clone(), first]), vec![11, 12]);
    }

    #[test]
    fn a_replacement_removes_the_rows_of_the_addressed_branch_schema() {
        let schema: DynIden = Alias::new("snap_3").into_iden();
        let Ok([statement]) = <[_; 1]>::try_from(delete_statements(Some(&schema), &[minted()])) else {
            panic!("one column names the row");
        };
        assert_statement_snapshot!("replaced-rows-a-replacement-removes-the-rows-of-the-addressed-branch-schema", statement);
    }
}
