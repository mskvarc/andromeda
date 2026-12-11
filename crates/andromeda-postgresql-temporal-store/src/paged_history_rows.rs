//! Reading back the rows a page whose streams can be cut reads before its
//! history (clause 6.3.10): the edges of its streams, the instances each keeps
//! of the cut, and the family of each stream's first instance.
//!
//! Every statement answers its rows ordered by Entity, so they are cut into
//! one run per Entity and each run is read back on its own: an Entity whose
//! rows do not read back is answered with its failure and the rest of the page
//! still reads.

use crate::{
    entity_history_runs::by_entity,
    error::TemporalStoreError,
    history_row_decode::{decode_attribute_kind, decode_attribute_name, decode_dataset_id, decode_stream_extent},
    temporal_store_invariant::TemporalStoreInvariant,
};
use andromeda_ngsi_ld_model::temporal::stream_edge::{StreamEdge, StreamEdgeRecord};
use andromeda_postgresql_stored_values::attribute_kind_code::attribute_type_of;
use andromeda_postgresql_temporal_query::{
    kept_counts::KEPT,
    page_edges::{EDGE, EDGE_GROUP, FIRST_INSTANT, LOWER_GROUP},
};
use andromeda_temporal::{
    error::TemporalError,
    port::paged_history::{EntityStreams, StreamCount, StreamOpening},
};
use chrono::{DateTime, Utc};
use sqlx::{Row, postgres::PgRow};

/// The answer `decode` reads back of every stream of each Entity `rows` hold.
///
/// # Errors
///
/// Returns [`TemporalStoreError`] when a row does not name its Entity.
pub(crate) fn entity_streams<Stream>(
    rows: &[PgRow],
    decode: impl Fn(&PgRow) -> Result<Stream, TemporalStoreError>,
) -> Result<Vec<EntityStreams<Stream>>, TemporalStoreError> {
    Ok(by_entity(rows)?
        .into_iter()
        .map(|(entity_id, run)| EntityStreams {
            entity_id,
            streams: run.iter().map(&decode).collect::<Result<Vec<_>, _>>().map_err(TemporalError::from),
        })
        .collect())
}

/// The count `column` of `row` holds.
fn count(row: &PgRow, column: &str) -> Result<u64, TemporalStoreError> {
    let stored: i64 = row.try_get(column)?;
    Ok(u64::try_from(stored).map_err(TemporalStoreInvariant::CountOutOfRange)?)
}

/// The edge record one row of the edge statement holds.
pub(crate) fn decode_stream_edge(row: &PgRow) -> Result<StreamEdgeRecord, TemporalStoreError> {
    let edge = row
        .try_get::<Option<DateTime<Utc>>, _>(EDGE)?
        .map(|instant| -> Result<StreamEdge, TemporalStoreError> {
            Ok(StreamEdge {
                instant,
                group: count(row, EDGE_GROUP)?,
                extent: decode_stream_extent(row)?,
            })
        })
        .transpose()?;
    Ok(StreamEdgeRecord {
        attribute_name: decode_attribute_name(row)?,
        dataset_id: decode_dataset_id(row)?,
        first: row.try_get(FIRST_INSTANT)?,
        edge,
        lower_group: count(row, LOWER_GROUP)?,
    })
}

/// The kept count one row of the kept-count statement holds.
pub(crate) fn decode_stream_count(row: &PgRow) -> Result<StreamCount, TemporalStoreError> {
    Ok(StreamCount {
        attribute_name: decode_attribute_name(row)?,
        dataset_id: decode_dataset_id(row)?,
        count: count(row, KEPT)?,
    })
}

/// The family one row of the opening statement holds.
pub(crate) fn decode_stream_opening(row: &PgRow) -> Result<StreamOpening, TemporalStoreError> {
    Ok(StreamOpening {
        attribute_name: decode_attribute_name(row)?,
        dataset_id: decode_dataset_id(row)?,
        family: attribute_type_of(decode_attribute_kind(row)?),
    })
}
