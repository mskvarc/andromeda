//! The read of a page whose streams a common cut may end, over one snapshot of
//! the store (clause 6.3.10).
//!
//! Every statement of the read runs on one connection in one `REPEATABLE
//! READ`, `READ ONLY` transaction, so the history it hands over is the history
//! the edges it was bounded by were read from, whatever is written meanwhile.
//! The transaction carries no setting of its own: each statement reads a page
//! of Entities as the history read does, under the plan cache's own choice
//! ([`ENTITY_READ_PLANNING`]), which settles on its generic plan, and drives
//! its reads from a function scan no plan runs in parallel. One scan of each
//! stream tells first how far it fills the page. A page every stream of which
//! holds fewer instances than it counts has no edge to read, and any other
//! reads the edges of its streams. Then come on demand the instances each
//! stream keeps of the cut and the family of each stream's first instance,
//! then the Scope events of the page and its history bounded by the cut. The
//! transaction is committed once the history's last row has been read, or when
//! the read is finished without its history, and the connection goes back to
//! its pool; a read let go of before either closes its connection, which ends
//! the transaction.

use crate::{
    error::TemporalStoreError,
    page_history_read::{entity_scope_events, scope_history_statement},
    paged_history_rows::{decode_stream_count, decode_stream_edge, decode_stream_fill, decode_stream_opening, entity_streams, unfilled_edges},
    repo::TemporalRepository,
    streamed_history::HistoryGrouping,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::stream_edge::StreamEdgeRecord;
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, instance_page::DirectedPage};
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_pool::snapshot_read::SnapshotRead;
use andromeda_postgresql_query::{history_source::HistoryBranch, query_names::QueryNames};
use andromeda_postgresql_seaquery::{statement::Statement, transaction::Isolation};
use andromeda_postgresql_temporal_query::{
    capped_count::InstanceCount,
    entity_reads::ENTITY_READ_PLANNING,
    history::build_temporal_history_query,
    kept_counts::build_kept_counts_query,
    page_edges::build_page_edges_query,
    page_fill::build_page_fill_query,
    stream_bound::StreamBound,
    stream_openings::build_stream_openings_query,
};
use andromeda_telemetry::statement::{ObservedStatement, observe_statement};
use andromeda_temporal::{
    error::TemporalError,
    port::{
        history_reader::HistoryStream,
        paged_history::{EntityStreams, OpenedPagedHistory, PagedHistoryRead, StreamCount, StreamOpening},
    },
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::postgres::PgRow;
use std::{collections::HashMap, num::NonZeroU32, slice, sync::Arc};

/// An open read of a page over one snapshot of the store.
struct SnapshotPagedRead {
    /// The transaction every statement of the read runs in.
    read: SnapshotRead,
    /// The relations the read takes history from.
    branch: HistoryBranch,
    /// The page every stream is walked as.
    page: DirectedPage,
    /// The dictionary keys the query's names resolved to.
    names: QueryNames,
    /// The attribute-name dictionary.
    attribute_names: Arc<dyn NameLookup<AttributeName>>,
    /// The entity-type-name dictionary.
    entity_type_names: Arc<dyn NameLookup<EntityTypeName>>,
}

impl TemporalRepository {
    /// Open the read of the page of `entity_ids` in `branch` walked as
    /// `page`, over one snapshot, beside the edges of its streams it reads
    /// first, each group counted up to one past `edge_group`. A page no stream
    /// fills has its edge records from the scan of its streams alone; its
    /// groups, smaller than the page, are counted whole.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a name lookup fails, no connection is
    /// free within the acquire deadline, the transaction cannot begin or the
    /// streams or their edges cannot be read.
    pub(crate) async fn open_page_snapshot(
        &self,
        branch: HistoryBranch,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
        page: DirectedPage,
        edge_group: u32,
    ) -> Result<OpenedPagedHistory, TemporalError> {
        let names = self.resolve_query_names(compiled).await?;
        let statement = build_page_fill_query(&branch, entity_ids, compiled, &names, page).map_err(TemporalStoreError::Render)?;
        let mut read = self
            .reads
            .begin_snapshot(Isolation::RepeatableRead, ENTITY_READ_PLANNING)
            .await
            .map_err(TemporalStoreError::from)?;
        let rows = fetched(&mut read, ObservedStatement::TemporalPageEdges, &statement).await?;
        let edges = if let Some(edges) = unfilled_edges(entity_streams(&rows, decode_stream_fill)?, page.size) {
            edges
        } else {
            let counting = InstanceCount::UpTo(u64::from(edge_group) + 1);
            let statement = build_page_edges_query(&branch, entity_ids, compiled, &names, page, counting).map_err(TemporalStoreError::Render)?;
            let rows = fetched(&mut read, ObservedStatement::TemporalPageEdges, &statement).await?;
            entity_streams(&rows, decode_stream_edge)?
        };
        let read = SnapshotPagedRead {
            read,
            branch,
            page,
            names,
            attribute_names: Arc::clone(&self.attribute_names),
            entity_type_names: Arc::clone(&self.entity_type_names),
        };
        Ok(OpenedPagedHistory { read: Box::new(read), edges })
    }
}

/// The rows `statement` answers in the snapshot `read` holds, observed as
/// `family`.
///
/// # Errors
///
/// Returns [`TemporalStoreError::Database`] when the statement fails.
async fn fetched(read: &mut SnapshotRead, family: ObservedStatement, statement: &impl Statement) -> Result<Vec<PgRow>, TemporalStoreError> {
    Ok(observe_statement(family, read.fetch(statement)).await?)
}

#[async_trait]
impl PagedHistoryRead for SnapshotPagedRead {
    async fn exact_edges(&mut self, entity_id: &Identifier, compiled: &CompiledTemporalQuery) -> Result<Vec<StreamEdgeRecord>, TemporalError> {
        let statement = build_page_edges_query(&self.branch, slice::from_ref(entity_id), compiled, &self.names, self.page, InstanceCount::Exact)
            .map_err(TemporalStoreError::Render)?;
        let rows = fetched(&mut self.read, ObservedStatement::TemporalPageEdges, &statement).await?;
        entity_streams(&rows, decode_stream_edge)?
            .into_iter()
            .find(|entity| entity.entity_id == *entity_id)
            .map_or_else(|| Ok(Vec::new()), |entity| entity.streams)
    }

    async fn kept_counts(
        &mut self,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
        cut: DateTime<Utc>,
        cap: NonZeroU32,
    ) -> Result<Vec<EntityStreams<StreamCount>>, TemporalError> {
        let statement = build_kept_counts_query(
            &self.branch,
            entity_ids,
            compiled,
            &self.names,
            self.page.direction,
            (cut, u64::from(cap.get())),
        )
        .map_err(TemporalStoreError::Render)?;
        let rows = fetched(&mut self.read, ObservedStatement::TemporalPageKeptCounts, &statement).await?;
        Ok(entity_streams(&rows, decode_stream_count)?)
    }

    async fn openings(&mut self, entity_ids: &[Identifier], compiled: &CompiledTemporalQuery) -> Result<Vec<EntityStreams<StreamOpening>>, TemporalError> {
        let statement = build_stream_openings_query(&self.branch, entity_ids, compiled, &self.names, self.page).map_err(TemporalStoreError::Render)?;
        let rows = fetched(&mut self.read, ObservedStatement::TemporalStreamOpenings, &statement).await?;
        Ok(entity_streams(&rows, decode_stream_opening)?)
    }

    async fn finish(self: Box<Self>) -> Result<(), TemporalError> {
        let SnapshotPagedRead { read, .. } = *self;
        read.end().await.map_err(TemporalStoreError::from)?;
        Ok(())
    }

    async fn history(
        self: Box<Self>,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
        cut: Option<DateTime<Utc>>,
    ) -> Result<HistoryStream, TemporalError> {
        let SnapshotPagedRead {
            mut read,
            branch,
            names,
            attribute_names,
            entity_type_names,
            ..
        } = *self;
        let scope = match scope_history_statement(&branch, entity_ids, compiled) {
            Some(statement) => entity_scope_events(&fetched(&mut read, ObservedStatement::TemporalScopeHistory, &statement).await?)?,
            None => HashMap::new(),
        };
        let statement = build_temporal_history_query(&branch, entity_ids, compiled, &names, StreamBound::CommonCut(cut)).map_err(TemporalStoreError::Render)?;
        let rows = read.stream(statement);
        Ok(HistoryGrouping::new(rows, entity_ids, scope, attribute_names, entity_type_names).into_stream())
    }
}
