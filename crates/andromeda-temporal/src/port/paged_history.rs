//! The read of a page of Query Temporal Evolution of Entities (clause 5.7.4)
//! whose streams a common cut may end (clause 6.3.10), over one snapshot of
//! the store.
//!
//! The edge of every stream is read first, without any value, and the policy
//! settles the cut, the refusal of an edge group too large and the range from
//! the edges alone. It then asks for what the cut needs (the instances each
//! stream keeps of a backward cut, the family of the streams the cut leaves
//! without an instance) and for the history bounded by the cut. The store
//! supplies each and decides nothing. Every read of the session sees the
//! snapshot its first one took, so the history agrees with the edges it was
//! bounded by. A read ends when its history has been read to its end, or when
//! the policy finishes it without reading its history; a read dropped before
//! either, cancelled or failed, gives up its snapshot without ending it.

use crate::{error::TemporalError, port::history_reader::HistoryStream};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::stream_edge::StreamEdgeRecord;
use andromeda_ngsi_ld_query::temporal::compiled::CompiledTemporalQuery;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::num::NonZeroU32;

/// What a paged read answered for the streams of one Entity of the page, or
/// the failure that kept them from reading back.
#[derive(Debug)]
pub struct EntityStreams<Stream> {
    /// The Entity the streams belong to.
    pub entity_id: Identifier,
    /// One answer per stream, or the failure of the Entity's rows to read
    /// back, which leaves the rest of the page reading.
    pub streams: Result<Vec<Stream>, TemporalError>,
}

/// The instances one stream keeps of a page's common cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamCount {
    /// The expanded name of the stream's attribute.
    pub attribute_name: AttributeName,
    /// The stream's `datasetId`, absent for the default instance.
    pub dataset_id: Option<Identifier>,
    /// The instances on the kept side of the cut, counted up to the cap the
    /// read was asked for.
    pub count: u64,
}

/// The family of the first instance of one stream's page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamOpening {
    /// The expanded name of the stream's attribute.
    pub attribute_name: AttributeName,
    /// The stream's `datasetId`, absent for the default instance.
    pub dataset_id: Option<Identifier>,
    /// The attribute family the first instance of the stream's page was
    /// written as.
    pub family: AttributeType,
}

/// A paged read just opened, beside the edges it read first.
pub struct OpenedPagedHistory {
    /// The read, holding its snapshot.
    pub read: Box<dyn PagedHistoryRead>,
    /// The edges of the streams of each Entity of the page holding an
    /// instance the query represents in its window, in the page's order: an
    /// Entity holding none is absent, and one whose edges do not read back is
    /// answered with that failure. Each group is counted up to one past the
    /// bound the read was opened with.
    pub edges: Vec<EntityStreams<StreamEdgeRecord>>,
}

/// An open read of a page whose streams a common cut may end, holding one
/// snapshot of the store until it is finished, its history has been read to
/// its end, or it is dropped.
#[async_trait]
pub trait PagedHistoryRead: Send {
    /// The edges of the streams of `entity_id`, every group counted whole,
    /// which the refusal of a group above the bound reports.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the read fails or the Entity's edges do
    /// not read back.
    async fn exact_edges(&mut self, entity_id: &Identifier, compiled: &CompiledTemporalQuery) -> Result<Vec<StreamEdgeRecord>, TemporalError>;

    /// The instances each stream of each of `entity_ids` keeps of the cut at
    /// `cut` the page's direction makes, counted up to `cap`.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the read fails.
    async fn kept_counts(
        &mut self,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
        cut: DateTime<Utc>,
        cap: NonZeroU32,
    ) -> Result<Vec<EntityStreams<StreamCount>>, TemporalError>;

    /// The family of the first instance of the page of each stream of each of
    /// `entity_ids`, the streams of an Entity in the order its history is
    /// handed over, so the first of an attribute's streams is the first
    /// instance the attribute's page holds.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the read fails.
    async fn openings(&mut self, entity_ids: &[Identifier], compiled: &CompiledTemporalQuery) -> Result<Vec<EntityStreams<StreamOpening>>, TemporalError>;

    /// End the read without reading its history: the way a page refused or
    /// otherwise answered before its first Entity lets go of its snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the read cannot be ended.
    async fn finish(self: Box<Self>) -> Result<(), TemporalError>;

    /// The history of each of `entity_ids`, handed over as
    /// [`TemporalHistoryReader::read_page_history`] hands it over, each stream
    /// read on the kept side of `cut`, the page's common cut, or whole when no
    /// stream was cut. The snapshot ends once the stream has ended or is
    /// dropped.
    ///
    /// [`TemporalHistoryReader::read_page_history`]: crate::port::history_reader::TemporalHistoryReader::read_page_history
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the Scope events cannot be read; the
    /// stream ends with the failure of the history read.
    async fn history(
        self: Box<Self>,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
        cut: Option<DateTime<Utc>>,
    ) -> Result<HistoryStream, TemporalError>;
}
