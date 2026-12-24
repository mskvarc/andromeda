//! The paged read of the stubbed broker: the edges, the kept counts, the
//! first instances and the history it reads from the page each entity reads
//! as, the way a store reads them from the history that page holds.
//!
//! The page a test gives an entity is the page a store reads to each stream's
//! own edge, so a stream the page marks cut ends on its last instant in the
//! direction of the page, and one it marks whole is counted as the page
//! counts every stream, ending on its counted instance of the page's size
//! when it holds that many. A read finished without its history is counted,
//! so a test sees the policy end it. An entity whose edges the broker holds
//! unreadable is answered with the failure a store answers for edge rows that
//! do not decode, and so is one whose kept counts it holds unreadable.

use crate::{
    error::TemporalError,
    port::{
        history_reader::{HistoryStream, TemporalHistoryObservation, TemporalHistoryOutcome},
        paged_history::{EntityStreams, OpenedPagedHistory, PagedHistoryRead, StreamCount, StreamOpening},
    },
    stub_broker::StubBroker,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{
    StreamExtent,
    TemporalHistoryRow,
    stream_edge::{StreamEdge, StreamEdgeRecord},
};
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, instance_page::DirectedPage};
use andromeda_ngsi_ld_render::temporal::page_cut::PageCounting;
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::{StreamExt, stream};
use indexmap::IndexMap;
use std::{
    collections::HashSet,
    num::NonZeroU32,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

/// One attribute stream: its attribute and its `datasetId`.
type StreamKey = (AttributeName, Option<Identifier>);

/// The paged read of the stubbed broker over the pages its entities read as.
pub(super) struct StubPagedRead {
    /// The page each entity of the read reads as, in the page's order.
    pages: Vec<(Identifier, Vec<TemporalHistoryRow>)>,
    /// The entities whose stored history does not read back.
    unreadable: HashSet<Identifier>,
    /// The entities whose kept counts do not read back.
    uncountable: HashSet<Identifier>,
    /// How the read's page counts the instances of each stream.
    counting: PageCounting,
    /// How many Entity histories the read has handed over.
    pulls: Arc<AtomicUsize>,
    /// How many paged reads were finished without their history being read.
    finished: Arc<AtomicUsize>,
}

impl StubBroker {
    /// The paged read of `entity_ids` under `compiled`, every stream walked
    /// as `page` walks it, beside the edges it read, each group counted up to
    /// one past `edge_group`.
    pub(super) fn paged_read(&self, entity_ids: &[Identifier], compiled: &CompiledTemporalQuery, page: DirectedPage, edge_group: u32) -> OpenedPagedHistory {
        let pages: Vec<(Identifier, Vec<TemporalHistoryRow>)> = entity_ids
            .iter()
            .map(|entity_id| (entity_id.clone(), self.rows_read(entity_id, compiled)))
            .collect();
        let counting = PageCounting::new(page, compiled.window.interval);
        let axis = compiled.window.timeproperty;
        let cap = Some(u64::from(edge_group) + 1);
        let edges = pages
            .iter()
            .filter_map(|(entity_id, rows)| {
                let streams = edge_records(rows, counting, axis, cap);
                (!streams.is_empty()).then(|| EntityStreams {
                    entity_id: entity_id.clone(),
                    streams: if self.unreadable_edges.contains(entity_id) {
                        Err(TemporalError::Persistence(PersistenceFailure::Undecodable))
                    } else {
                        Ok(streams)
                    },
                })
            })
            .collect();
        let read = StubPagedRead {
            pages,
            unreadable: self.unreadable.clone(),
            uncountable: self.unreadable_counts.clone(),
            counting,
            pulls: Arc::clone(&self.history_pulls),
            finished: Arc::clone(&self.finished_reads),
        };
        OpenedPagedHistory { read: Box::new(read), edges }
    }
}

/// The attribute rows of `rows`, grouped by stream in the order they first
/// appear.
fn streams_of(rows: &[TemporalHistoryRow]) -> IndexMap<StreamKey, Vec<&TemporalHistoryRow>> {
    let mut streams: IndexMap<StreamKey, Vec<&TemporalHistoryRow>> = IndexMap::new();
    for row in rows.iter().filter(|row| !row.attribute_name.is_scope()) {
        streams.entry((row.attribute_name.clone(), row.dataset_id.clone())).or_default().push(row);
    }
    streams
}

/// The edge record of every stream of `rows` on `axis`, as `counting` counts
/// its instances, each group counted up to `cap`.
fn edge_records(rows: &[TemporalHistoryRow], counting: PageCounting, axis: TimeProp, cap: Option<u64>) -> Vec<StreamEdgeRecord> {
    streams_of(rows)
        .into_iter()
        .filter_map(|((attribute_name, dataset_id), stream)| {
            let walked = counting.walked(stream.iter().filter_map(|row| row.time_axis(axis)));
            let first = *walked.first()?;
            let counted = |at: DateTime<Utc>| {
                let group = u64::try_from(walked.iter().filter(|instant| **instant == at).count()).unwrap_or(u64::MAX);
                cap.map_or(group, |cap| group.min(cap))
            };
            let edge = if stream.iter().any(|row| row.stream_extent == StreamExtent::Cut) {
                walked.last().map(|instant| (*instant, StreamExtent::Cut))
            } else {
                counting.edge(&walked)
            };
            Some(StreamEdgeRecord {
                attribute_name,
                dataset_id,
                first,
                edge: edge.map(|(instant, extent)| StreamEdge {
                    instant,
                    group: counted(instant),
                    extent,
                }),
                lower_group: counting.uncounted.map_or(0, counted),
            })
        })
        .collect()
}

impl StubPagedRead {
    /// The page of `entity_id` the read holds.
    fn page_of(&self, entity_id: &Identifier) -> &[TemporalHistoryRow] {
        self.pages
            .iter()
            .find(|(held, _)| held == entity_id)
            .map_or(&[][..], |(_, rows)| rows.as_slice())
    }

    /// Whether a response cut at `cut` keeps `row`.
    fn kept(&self, row: &TemporalHistoryRow, cut: DateTime<Utc>, axis: TimeProp) -> bool {
        row.attribute_name.is_scope() || row.time_axis(axis).is_some_and(|instant| self.counting.direction.holds(cut, instant))
    }
}

#[async_trait]
impl PagedHistoryRead for StubPagedRead {
    async fn exact_edges(&mut self, entity_id: &Identifier, compiled: &CompiledTemporalQuery) -> Result<Vec<StreamEdgeRecord>, TemporalError> {
        Ok(edge_records(self.page_of(entity_id), self.counting, compiled.window.timeproperty, None))
    }

    async fn kept_counts(
        &mut self,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
        cut: DateTime<Utc>,
        cap: NonZeroU32,
    ) -> Result<Vec<EntityStreams<StreamCount>>, TemporalError> {
        let axis = compiled.window.timeproperty;
        Ok(entity_ids
            .iter()
            .map(|entity_id| EntityStreams {
                entity_id: entity_id.clone(),
                streams: if self.uncountable.contains(entity_id) {
                    Err(TemporalError::Persistence(PersistenceFailure::Undecodable))
                } else {
                    Ok(streams_of(self.page_of(entity_id))
                        .into_iter()
                        .map(|((attribute_name, dataset_id), stream)| StreamCount {
                            attribute_name,
                            dataset_id,
                            count: u64::try_from(stream.iter().filter(|row| self.kept(row, cut, axis)).count())
                                .unwrap_or(u64::MAX)
                                .min(u64::from(cap.get())),
                        })
                        .collect())
                },
            })
            .collect())
    }

    async fn openings(&mut self, entity_ids: &[Identifier], _compiled: &CompiledTemporalQuery) -> Result<Vec<EntityStreams<StreamOpening>>, TemporalError> {
        Ok(entity_ids
            .iter()
            .map(|entity_id| EntityStreams {
                entity_id: entity_id.clone(),
                streams: Ok(streams_of(self.page_of(entity_id))
                    .into_iter()
                    .filter_map(|((attribute_name, dataset_id), stream)| {
                        Some(StreamOpening {
                            attribute_name,
                            dataset_id,
                            family: stream.first()?.attribute_type,
                        })
                    })
                    .collect()),
            })
            .collect())
    }

    async fn finish(self: Box<Self>) -> Result<(), TemporalError> {
        self.finished.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn history(
        self: Box<Self>,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
        cut: Option<DateTime<Utc>>,
    ) -> Result<HistoryStream, TemporalError> {
        let axis = compiled.window.timeproperty;
        let answers: Vec<_> = entity_ids
            .iter()
            .filter_map(|entity_id| {
                if self.unreadable.contains(entity_id) {
                    return Some(Ok((entity_id.clone(), Err(TemporalError::Persistence(PersistenceFailure::Undecodable)))));
                }
                let observations: Vec<TemporalHistoryObservation> = self
                    .page_of(entity_id)
                    .iter()
                    .filter(|row| cut.is_none_or(|cut| self.kept(row, cut, axis)))
                    .map(|row| TemporalHistoryObservation {
                        row: row.clone(),
                        identity: None,
                    })
                    .collect();
                (!observations.is_empty()).then(|| Ok((entity_id.clone(), Ok(TemporalHistoryOutcome { observations }))))
            })
            .collect();
        let pulls = Arc::clone(&self.pulls);
        Ok(stream::iter(answers)
            .inspect(move |_| {
                pulls.fetch_add(1, Ordering::Relaxed);
            })
            .boxed())
    }
}
