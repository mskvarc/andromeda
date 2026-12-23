//! Reading the rows of one entity's aggregation statement as the aggregates
//! they compute (clause 4.5.19).

use crate::{
    aggregation_group_key_decode::decode_group_keys,
    aggregation_row_decode::{decode_aggregation_group_span, decode_aggregation_row, projected_column},
    error::TemporalStoreError,
    stored_aggregation_error::AggregationColumn,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::aggregation_row::TemporalAggregationRow;
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, grouping::term_names::TermNames};
use andromeda_postgresql_temporal_query::{
    aggregation_group::{AggregationGroupSpan, PromotedGroupFacets, ensure_uniform_aggregation_groups},
    aggregation_grouping::promoted_facets,
};
use andromeda_temporal::error::TemporalError;
use chrono::{DateTime, Utc};
use sqlx::postgres::PgRow;

/// What the group behind each row of one entity's aggregation statement spans,
/// in the order of the rows.
///
/// # Errors
///
/// Returns [`TemporalError`] when a row does not read back.
pub(crate) fn decode_group_spans(pg_rows: &[PgRow]) -> Result<Vec<AggregationGroupSpan>, TemporalError> {
    pg_rows
        .iter()
        .map(|pg_row| decode_aggregation_group_span(pg_row).map_err(TemporalError::from))
        .collect()
}

/// The aggregates the rows of `entity_id`'s aggregation statement compute, one
/// per period of one stream, refused when a group spans inputs of different
/// meaning; `spans` says what the group behind each row does.
///
/// # Errors
///
/// Returns [`TemporalError`] when a group mixes units, families or value
/// shapes a requested method cannot span, or a row does not read back.
pub(crate) fn decode_aggregation_rows(
    pg_rows: &[PgRow],
    spans: &[AggregationGroupSpan],
    entity_id: &Identifier,
    compiled: &CompiledTemporalQuery,
) -> Result<Vec<TemporalAggregationRow>, TemporalError> {
    // A unit-sensitive aggregate over values that do not share a unit, a family
    // or a shape has no meaning and the broker converts nothing, so the group
    // spans are checked before any aggregate is decoded.
    // A facet promoted to an `aggrGroupBy` key splits the groups rather than
    // contradicting them, so the guard skips its uniformity check.
    let promoted = compiled
        .representation
        .grouping
        .as_ref()
        .map_or(PromotedGroupFacets::default(), promoted_facets);
    ensure_uniform_aggregation_groups(spans, &compiled.representation.aggr_methods, promoted)
        .map_err(TemporalStoreError::from)
        .map_err(TemporalError::from)?;

    let mut periods = Vec::with_capacity(pg_rows.len());
    for (pg_row, span) in pg_rows.iter().zip(spans) {
        let mut row = decode_aggregation_row(pg_row, span).map_err(TemporalError::from)?;
        if let Some(grouping) = &compiled.representation.grouping {
            row.group_keys =
                decode_group_keys(pg_row, grouping, entity_id, row.dataset_id.as_ref(), row.attribute_type, span.units).map_err(TemporalError::from)?;
        }
        periods.push(row);
    }

    Ok(periods)
}

/// Group each term of `names` by its name in the grouping of `compiled`.
pub(crate) fn group_by_name(compiled: &mut CompiledTemporalQuery, names: TermNames) {
    if let Some(grouping) = &mut compiled.representation.grouping {
        grouping.by_name(names);
    }
}

/// The instant the periods of an aggregation statement were laid from, which
/// every row of it reports; `None` when it laid no grid or read no period.
///
/// # Errors
///
/// Returns [`TemporalError`] when the reported origin does not read back as
/// an instant.
pub(crate) fn decode_period_origin(pg_rows: &[PgRow]) -> Result<Option<DateTime<Utc>>, TemporalError> {
    match pg_rows.first() {
        Some(pg_row) => projected_column(pg_row, AggregationColumn::PeriodOrigin.into()).map_err(TemporalError::from),
        None => Ok(None),
    }
}
