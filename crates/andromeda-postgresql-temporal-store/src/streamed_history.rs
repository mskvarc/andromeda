//! The history of every Entity of a page, read in one statement and handed
//! over one Entity at a time in the page's order (clauses 5.7.3 and 5.7.4).
//!
//! The statement reads each Entity on its own inside it and returns the rows
//! in the order of the page, so the rows of one Entity arrive together. They
//! are grouped as they arrive and each completed run is decoded on its own,
//! the dictionaries asked for the names of each run's keys, so the read holds
//! the rows of one Entity at a time. One whose rows do not read back is
//! answered with its failure in its place and the rest of the page still
//! reads.
//!
//! Clause 4.18 reifies the Scope in the temporal representation and it is
//! stored apart from attribute history, so the Scope events of the page are
//! read whole first (a few rows per Entity) and each leads its Entity's
//! attribute instances, which is the order annex C clause C.5.16 renders. An
//! Entity with Scope events and no attribute row in the window is handed over
//! in its place too.
//!
//! A run whose names the dictionaries do not hold in memory, or that comes
//! while their check of the schema stamp is due, ends the read first: the
//! rest of the page is read into memory and the connection goes back to its
//! pool before the dictionaries read through it, so the read never waits for
//! its own connection.
//!
//! The statement is observed from the moment it is sent to its last row or
//! its failure; a read abandoned before then records nothing.

use crate::{
    entity_history_runs::{assembled_entity_history, entity_of},
    error::TemporalStoreError,
    page_history_read::ScopeEvents,
    repo::TemporalRepository,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_query::temporal::compiled::CompiledTemporalQuery;
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_pool::{pool_share::PoolLane, row_stream::RowStream, unread_rows::UnreadRows};
use andromeda_postgresql_query::history_source::HistoryBranch;
use andromeda_postgresql_temporal_query::{entity_reads::ENTITY_READ_PLANNING, history::build_temporal_history_query, stream_bound::StreamBound};
use andromeda_telemetry::{
    operation::Outcome,
    statement::{ObservedStatement, record_statement},
};
use andromeda_temporal::{
    error::TemporalError,
    port::history_reader::{HistoryStream, TemporalHistoryObservation, TemporalHistoryOutcome},
};
use futures::{
    StreamExt,
    stream::{empty, try_unfold},
};
use sqlx::postgres::PgRow;
use std::{
    collections::VecDeque,
    mem::{replace, take},
    sync::Arc,
    time::Instant,
};

/// One Entity of the page: its identifier and its history, or the failure
/// that kept its history from reading back.
type EntityAnswer = (Identifier, Result<TemporalHistoryOutcome, TemporalError>);

/// The rows of a page's history being grouped into its Entities.
pub(crate) struct HistoryGrouping {
    /// The rows not yet read.
    rows: UnreadRows,
    /// When the statement the rows answer was sent; `None` once its rows have
    /// ended and it has been recorded.
    sent: Option<Instant>,
    /// The Entities of the page not yet handed over, in the page's order.
    pending: VecDeque<Identifier>,
    /// The Scope events of the Entities not yet handed over.
    scope: ScopeEvents,
    /// The Entities ready to be handed over, in the page's order.
    ready: VecDeque<EntityAnswer>,
    /// The rows of the Entity being read.
    group: Vec<PgRow>,
    /// The Entity being read.
    current: Option<Identifier>,
    /// The attribute-name dictionary.
    attribute_names: Arc<dyn NameLookup<AttributeName>>,
    /// The entity-type-name dictionary.
    entity_type_names: Arc<dyn NameLookup<EntityTypeName>>,
}

impl HistoryGrouping {
    /// The grouping of `rows`, the history of `entity_ids` in their order,
    /// read beside their Scope events `scope`, its statement sent now.
    pub(crate) fn new(
        rows: RowStream,
        entity_ids: &[Identifier],
        scope: ScopeEvents,
        attribute_names: Arc<dyn NameLookup<AttributeName>>,
        entity_type_names: Arc<dyn NameLookup<EntityTypeName>>,
    ) -> HistoryGrouping {
        HistoryGrouping {
            rows: UnreadRows::Arriving(rows),
            sent: Some(Instant::now()),
            // clone: the stream outlives the page's identifiers, and walks them to hand over Scope-only Entities in place.
            pending: entity_ids.iter().cloned().collect(),
            scope,
            ready: VecDeque::new(),
            group: Vec::new(),
            current: None,
            attribute_names,
            entity_type_names,
        }
    }

    /// The Entities of the page, handed over one at a time as their rows
    /// arrive.
    pub(crate) fn into_stream(self) -> HistoryStream {
        try_unfold(self, HistoryGrouping::next).boxed()
    }

    /// The next Entity of the page, with what is left of the grouping, or
    /// `None` once every Entity has been handed over.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the read fails, a row names no Entity, or
    /// a dictionary cannot be read.
    async fn next(mut self) -> Result<Option<(EntityAnswer, HistoryGrouping)>, TemporalError> {
        loop {
            if let Some(answer) = self.ready.pop_front() {
                return Ok(Some((answer, self)));
            }
            let next_row = self.rows.next().await;
            if let Some(sent) = self.sent.take_if(|_| !matches!(next_row, Ok(Some(_)))) {
                record_statement(ObservedStatement::TemporalHistory, sent, Outcome::of(&next_row));
            }
            let Some(row) = next_row.map_err(TemporalStoreError::from)? else {
                self.finish_page().await?;
                if self.ready.is_empty() {
                    return Ok(None);
                }
                continue;
            };
            let entity_id = entity_of(&row)?;
            if self.current.as_ref().is_some_and(|current| *current != entity_id) {
                let group = replace(&mut self.group, vec![row]);
                if let Some(finished) = self.current.replace(entity_id) {
                    self.finish_group(finished, &group).await?;
                }
            } else {
                self.current = Some(entity_id);
                self.group.push(row);
            }
        }
    }

    /// Hand over the Entity being read once the rows have ended, then every
    /// Entity left that holds Scope events alone.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a dictionary cannot be read.
    async fn finish_page(&mut self) -> Result<(), TemporalError> {
        let group = take(&mut self.group);
        if let Some(finished) = self.current.take() {
            self.finish_group(finished, &group).await?;
        }
        while let Some(entity_id) = self.pending.pop_front() {
            self.hand_over_scope(entity_id);
        }
        Ok(())
    }

    /// Hand over the Entities before `entity_id` in the page that hold Scope
    /// events and no attribute row, then `entity_id` with its Scope events
    /// leading the attribute instances its rows `group` read back as.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a dictionary cannot be read.
    async fn finish_group(&mut self, entity_id: Identifier, group: &[PgRow]) -> Result<(), TemporalError> {
        while let Some(before) = self.pending.pop_front() {
            if before == entity_id {
                break;
            }
            self.hand_over_scope(before);
        }
        let attributes = assembled_entity_history(
            group,
            self.attribute_names.as_ref(),
            self.entity_type_names.as_ref(),
            released(&mut self.rows, &mut self.sent),
        )
        .await?;
        let scope = self.scope.remove(&entity_id).unwrap_or_else(|| Ok(Vec::new()));
        let observations = scope.and_then(|mut observations| {
            observations.extend(attributes?);
            Ok(observations)
        });
        self.ready.push_back((entity_id, outcome(observations)));
        Ok(())
    }

    /// Hand over `entity_id` with its Scope events alone, when it holds any.
    fn hand_over_scope(&mut self, entity_id: Identifier) {
        if let Some(scope) = self.scope.remove(&entity_id) {
            self.ready.push_back((entity_id, outcome(scope)));
        }
    }
}

/// End the read whose remaining `rows` are still arriving by reading them
/// into memory, which hands its connection back to its pool, and record the
/// statement sent at `sent` as ended there.
///
/// # Errors
///
/// Returns [`TemporalStoreError`] when the read fails.
async fn released(rows: &mut UnreadRows, sent: &mut Option<Instant>) -> Result<(), TemporalStoreError> {
    let released = rows.release().await;
    if let Some(sent) = sent.take() {
        record_statement(ObservedStatement::TemporalHistory, sent, Outcome::of(&released));
    }
    Ok(released?)
}

/// The history `observations` read back as, or the failure that kept them
/// from it.
fn outcome(observations: Result<Vec<TemporalHistoryObservation>, TemporalStoreError>) -> Result<TemporalHistoryOutcome, TemporalError> {
    observations
        .map(|observations| TemporalHistoryOutcome { observations })
        .map_err(TemporalError::from)
}

impl TemporalRepository {
    /// The history of each of `entity_ids` the compiled query selects, one
    /// Entity at a time in the order of `entity_ids`, the Scope events of each
    /// leading its attribute instances. An Entity the query selects nothing of
    /// is not handed over.
    ///
    /// The read holds its connection until its last row has been handed over;
    /// a stream dropped before that closes the connection.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a name lookup or the Scope read fails,
    /// or no connection is free within the acquire deadline; the stream ends
    /// with the failure of the history read.
    pub(crate) async fn stream_entities_history(
        &self,
        branch: &HistoryBranch,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
    ) -> Result<HistoryStream, TemporalError> {
        if entity_ids.is_empty() {
            return Ok(empty().boxed());
        }
        let names = self.resolve_query_names(compiled).await?;
        let statement = build_temporal_history_query(branch, entity_ids, compiled, &names, StreamBound::OwnEdge).map_err(TemporalStoreError::Render)?;
        let scope = self.read_entities_scope_history(branch, entity_ids, compiled).await?;
        let rows = self
            .reads
            .acquire_planned(PoolLane::Reads, ENTITY_READ_PLANNING)
            .await
            .map_err(TemporalStoreError::from)?
            .stream(statement);
        let attribute_names = Arc::clone(&self.attribute_names);
        let entity_type_names = Arc::clone(&self.entity_type_names);
        Ok(HistoryGrouping::new(rows, entity_ids, scope, attribute_names, entity_type_names).into_stream())
    }
}
