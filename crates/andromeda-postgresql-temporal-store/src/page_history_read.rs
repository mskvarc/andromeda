//! Reading the Scope events, or the aggregates, of every entity of a page in
//! one statement each (clauses 5.7.3 and 5.7.4).
//!
//! The statements read each entity on its own inside them, and the rows come
//! back ordered by entity, so every entity is decoded from its own run: one
//! whose rows do not read back is answered as its failure and the rest of the
//! page still reads.

use crate::{
    aggregation_rows_read::{decode_aggregation_rows, decode_group_spans, decode_period_origin, group_by_name},
    entity_history_runs::by_entity,
    error::TemporalStoreError,
    repo::TemporalRepository,
    scope_history_read::decode_scope_history,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, grouping::term_names::TermNames};
use andromeda_postgresql_query::history_source::HistoryBranch;
use andromeda_postgresql_seaquery::unnest::UnnestAliased;
use andromeda_postgresql_temporal_query::{
    entity_reads::ENTITY_READ_PLANNING,
    history::build_temporal_history_query,
    scope_history::{build_scope_history_query, scope_is_selected},
    stream_bound::StreamBound,
};
use andromeda_telemetry::statement::ObservedStatement;
use andromeda_temporal::{
    error::TemporalError,
    group_naming::{GroupNaming, NamedGroups},
    port::history_reader::{TemporalAggregationOutcome, TemporalHistoryObservation},
};
use chrono::{DateTime, Utc};
use sea_query::SelectStatement;
use sqlx::postgres::PgRow;
use std::{borrow::Cow, collections::HashMap};

/// What a read of several entities answered for each of them: its rows, or
/// the failure that kept them from reading back. An entity the read found
/// nothing of is absent.
type EntityAnswers<T> = HashMap<Identifier, Result<T, TemporalError>>;

/// The Scope events each Entity of a page holds, or the failure that kept
/// them from reading back.
pub(crate) type ScopeEvents = HashMap<Identifier, Result<Vec<TemporalHistoryObservation>, TemporalStoreError>>;

/// The statement reading the Scope events of each of `entity_ids` the
/// compiled window selects, `None` when the representation carries no Scope and
/// nothing is read.
pub(crate) fn scope_history_statement(
    branch: &HistoryBranch,
    entity_ids: &[Identifier],
    compiled: &CompiledTemporalQuery,
) -> Option<UnnestAliased<SelectStatement>> {
    scope_is_selected(compiled).then(|| build_scope_history_query(branch, entity_ids, compiled))
}

/// The Scope events the rows of the statement [`scope_history_statement`]
/// builds hold for each Entity.
///
/// # Errors
///
/// Returns [`TemporalError`] when a row does not name its Entity.
pub(crate) fn entity_scope_events(rows: &[PgRow]) -> Result<ScopeEvents, TemporalError> {
    Ok(by_entity(rows)?
        .into_iter()
        .map(|(entity_id, run)| (entity_id, decode_scope_history(run)))
        .collect())
}

impl TemporalRepository {
    /// The Scope events of each of `entity_ids` the compiled window selects,
    /// none when the request's `attrs` leaves the Scope out.
    ///
    /// Clause 4.18 makes the Scope "a special scope Property that is
    /// non-reified in the normalized Entity representation and reified in the
    /// temporal representation of an Entity", and Table 6.18.3.2-1 lets a
    /// request narrow to it through `attrs`, which annex C clause C.5.16 does
    /// with `attrs=speed,scope`. An `attrs` that names other members alone
    /// therefore skips the read entirely rather than reading rows the response
    /// would drop.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the statement fails or a row does not
    /// name its entity.
    pub(crate) async fn read_entities_scope_history(
        &self,
        branch: &HistoryBranch,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
    ) -> Result<ScopeEvents, TemporalError> {
        let Some(statement) = scope_history_statement(branch, entity_ids, compiled) else {
            return Ok(HashMap::new());
        };
        let rows = self
            .execute_temporal_query(ObservedStatement::TemporalScopeHistory, &statement, ENTITY_READ_PLANNING)
            .await?;
        entity_scope_events(&rows)
    }

    /// The aggregated periods of each of `entity_ids` the compiled query
    /// selects, with the origin each was laid from, their groups named as
    /// `naming` names them.
    ///
    /// One statement answers them all. A second one reads the entities in which
    /// a vocabulary term and another value name one group of a period, those
    /// terms grouped by their name.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a name lookup or the statement fails.
    pub(crate) async fn read_entities_aggregation(
        &self,
        branch: &HistoryBranch,
        entity_ids: &[Identifier],
        compiled: &CompiledTemporalQuery,
        naming: GroupNaming<'_>,
    ) -> Result<EntityAnswers<TemporalAggregationOutcome>, TemporalError> {
        let names = self.resolve_query_names(compiled).await?;
        let mut answers = EntityAnswers::new();
        let mut compiled = Cow::Borrowed(compiled);
        let mut unnamed = Cow::Borrowed(entity_ids);
        while !unnamed.is_empty() {
            let statement = build_temporal_history_query(branch, &unnamed, &compiled, &names, StreamBound::OwnEdge).map_err(TemporalStoreError::Render)?;
            let rows = self
                .execute_temporal_query(ObservedStatement::TemporalAggregation, &statement, ENTITY_READ_PLANNING)
                .await?;
            let mut alike = TermNames::default();
            let mut again = Vec::new();
            for (entity_id, run) in by_entity(&rows)? {
                match named_periods(run, &entity_id, &compiled, naming) {
                    Ok((NamedGroups::Named(periods), origin)) => {
                        answers.insert(entity_id, Ok(TemporalAggregationOutcome { periods, origin }));
                    }
                    Ok((NamedGroups::ReadAlike(terms), _)) => {
                        alike.extend(terms);
                        again.push(entity_id);
                    }
                    Err(error) => {
                        answers.insert(entity_id, Err(error));
                    }
                }
            }
            if !alike.is_empty() {
                group_by_name(compiled.to_mut(), alike);
            }
            unnamed = Cow::Owned(again);
        }
        Ok(answers)
    }
}

/// The periods the rows `run` of `entity_id` hold, their groups named as
/// `naming` names them, with the origin they were laid from.
///
/// # Errors
///
/// As for [`decode_aggregation_rows`].
fn named_periods(
    run: &[PgRow],
    entity_id: &Identifier,
    compiled: &CompiledTemporalQuery,
    naming: GroupNaming<'_>,
) -> Result<(NamedGroups, Option<DateTime<Utc>>), TemporalError> {
    let spans = decode_group_spans(run)?;
    let periods = decode_aggregation_rows(run, &spans, entity_id, compiled)?;
    Ok((naming.name(periods), decode_period_origin(run)?))
}
