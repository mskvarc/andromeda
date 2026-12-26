//! Reading back the rows a page whose streams can be cut reads before its
//! history (clause 6.3.10): how far its streams fill it, their edges, the
//! instances each keeps of the cut, and the family of each stream's first
//! instance.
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
    page_fill::HELD,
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

/// How far one stream fills a page, as the scan of the stream found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StreamFill {
    /// The instances the scan found, at least as many as the page counts when
    /// the stream holds that many.
    pub(crate) held: u64,
    /// The stream's edge record when it holds fewer: without an edge, every
    /// instance on the lower bound counted.
    pub(crate) unfilled: StreamEdgeRecord,
}

/// How far the stream one row of the fill statement holds fills its page.
pub(crate) fn decode_stream_fill(row: &PgRow) -> Result<StreamFill, TemporalStoreError> {
    Ok(StreamFill {
        held: count(row, HELD)?,
        unfilled: StreamEdgeRecord {
            attribute_name: decode_attribute_name(row)?,
            dataset_id: decode_dataset_id(row)?,
            first: row.try_get(FIRST_INSTANT)?,
            edge: None,
            lower_group: count(row, LOWER_GROUP)?,
        },
    })
}

/// The edge records of a page counting `size` instances of each stream, whose
/// streams fill it as `fills` say, or `None` when one of them holds that many,
/// so where its page ends is for the edge statement to find.
pub(crate) fn unfilled_edges(fills: Vec<EntityStreams<StreamFill>>, size: u32) -> Option<Vec<EntityStreams<StreamEdgeRecord>>> {
    let filled = |fill: &StreamFill| fill.held >= u64::from(size);
    if fills.iter().flat_map(|entity| &entity.streams).flatten().any(filled) {
        return None;
    }
    Some(
        fills
            .into_iter()
            .map(|EntityStreams { entity_id, streams }| EntityStreams {
                entity_id,
                streams: streams.map(|fills| fills.into_iter().map(|fill| fill.unfilled).collect()),
            })
            .collect(),
    )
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

#[cfg(test)]
mod tests {
    use crate::{
        error::TemporalStoreError,
        paged_history_rows::{StreamFill, unfilled_edges},
        temporal_store_invariant::TemporalStoreInvariant,
    };
    use andromeda_ngsi_ld_model::temporal::stream_edge::StreamEdgeRecord;
    use andromeda_temporal::{error::TemporalError, port::paged_history::EntityStreams};
    use pretty_assertions::assert_eq;

    /// A stream whose scan found `held` instances, `lower_group` of them on the
    /// lower bound of the window.
    fn fill(held: u64, lower_group: u64) -> StreamFill {
        StreamFill {
            held,
            unfilled: StreamEdgeRecord {
                attribute_name: "https://example.org/speed".parse().expect("a valid attribute name"),
                dataset_id: None,
                first: "2026-12-24T06:00:00Z".parse().expect("an RFC 3339 instant"),
                edge: None,
                lower_group,
            },
        }
    }

    /// The Entity numbered `number`, its streams answered as `streams`.
    fn entity<Stream>(number: u32, streams: Result<Vec<Stream>, TemporalError>) -> EntityStreams<Stream> {
        EntityStreams {
            entity_id: format!("urn:ngsi-ld:Vehicle:{number}").parse().expect("a valid identifier"),
            streams,
        }
    }

    /// Clause 6.3.10: a stream holding fewer instances than the page counts
    /// ends nowhere within it, so its record names no edge, and the instances
    /// on the lower bound are those the scan counted.
    #[test]
    fn a_page_no_stream_fills_has_a_record_without_an_edge_for_each_stream() {
        let edges = unfilled_edges(vec![entity(1, Ok(vec![fill(99, 3), fill(1, 0)])), entity(2, Ok(vec![fill(4, 4)]))], 100).expect("no stream fills the page");
        let records: Vec<_> = edges
            .into_iter()
            .map(|entity| (entity.entity_id.to_string(), entity.streams.expect("the streams read back")))
            .collect();
        assert_eq!(
            records,
            vec![
                ("urn:ngsi-ld:Vehicle:1".to_owned(), vec![fill(99, 3).unfilled, fill(1, 0).unfilled]),
                ("urn:ngsi-ld:Vehicle:2".to_owned(), vec![fill(4, 4).unfilled]),
            ]
        );
    }

    /// The scan stops at the instances the page counts, so a stream it finds
    /// that many of may hold more.
    #[test]
    fn a_page_one_stream_fills_is_left_to_the_edge_statement() {
        assert!(unfilled_edges(vec![entity(1, Ok(vec![fill(2, 0)])), entity(2, Ok(vec![fill(5, 0), fill(100, 0)]))], 100).is_none());
    }

    /// An Entity whose streams did not read back keeps its failure in its
    /// place, and the rest of the page its records.
    #[test]
    fn an_entity_whose_streams_do_not_read_back_keeps_its_failure() {
        let out_of_range = u64::try_from(-1_i64).expect_err("a negative count");
        let failure = TemporalError::from(TemporalStoreError::from(TemporalStoreInvariant::CountOutOfRange(out_of_range)));
        let edges = unfilled_edges(vec![entity(1, Err(failure)), entity(2, Ok(vec![fill(2, 0)]))], 100).expect("no stream fills the page");
        assert_eq!(edges.iter().map(|entity| entity.streams.is_ok()).collect::<Vec<_>>(), vec![false, true]);
    }
}
