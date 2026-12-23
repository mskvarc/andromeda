//! Setting apart the staged local rows that the filters of a request leave out.
//!
//! A row set apart is none of the instances aggregated, and still keys the groups
//! and dates the periods. Where every holder narrows its own part, the filters
//! are read over the part held here before the answers join it. Where they are
//! applied after the merge, its leaves are known to hold over the merged entity
//! or not, and a row is tested by the leaves that read its own Attribute alone. The
//! answered instances were tested in memory before they were staged.
//!
//! The rows are tested where they are, whatever the length of the history. Only
//! the instances of a Relationship a filter follows are read back: what they link
//! to was read from every holder and is told in memory, as settling the filters
//! told it, over the same instances.

use crate::{
    error::TemporalStoreError,
    history_row_decode::decode_history_row,
    merged_aggregation::{
        StagedWrites,
        held_versions::{StagedRow, set_apart, staged_history},
    },
    repo::TemporalRepository,
};
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, identifier::Identifier};
use andromeda_ngsi_ld_query::{split_filter::LeafTruths, temporal::compiled::CompiledTemporalQuery};
use andromeda_postgresql_query::{history_source::HistoryBranch, query_names::QueryNames};
use andromeda_postgresql_seaquery::{pg_array::is_any_of, statement::Statement};
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use andromeda_postgresql_temporal_query::{
    alias::Ah,
    history::history_rows,
    merged_aggregation::{instances_to_merge, set_filtered_apart, set_unmet_apart},
};
use andromeda_temporal::{
    error::TemporalError,
    merged_instances::held_instance::{HeldInstance, InstanceRole},
    merged_parts::MergedEntity,
    split_narrowing::EntityRestriction,
};
use sea_query::{Expr, SelectStatement, UpdateStatement};
use sqlx::PgConnection;

/// The rows of `entity_id` held here that are staged by `writes`, of the
/// Relationships keyed `followed`, inside the window of `compiled`, whole.
fn followed_rows(
    entity_id: &Identifier,
    (compiled, names): (&CompiledTemporalQuery, &QueryNames),
    followed: Vec<AttributeNameKey>,
    writes: &StagedWrites,
) -> SelectStatement {
    let (branch, of) = staged_history(entity_id);
    let of_a_followed = is_any_of(Expr::col((Ah, HistoryGrain::AttributeNameKey)), followed.into_iter().map(AttributeNameKey::get));
    history_rows(&branch, &of, instances_to_merge(compiled, names).add(of_a_followed).add(writes.held_here()))
}

/// The update that sets the rows of `entity_id` held here apart, staged in
/// `staging` by `writes`, that `compiled` leaves out of the merged Entity, over
/// which its leaves hold as `truths` says; `None` when there are none to test.
///
/// # Errors
///
/// Returns [`TemporalStoreError`] when the statement cannot be rendered.
fn unmet_rows_apart(
    staging: &HistoryBranch,
    entity_id: &Identifier,
    query: (&CompiledTemporalQuery, &QueryNames),
    truths: &LeafTruths,
    writes: &StagedWrites,
) -> Result<Option<UpdateStatement>, TemporalStoreError> {
    set_unmet_apart(staging, entity_id, query, truths, writes.held_here(), writes.apart_write()).map_err(TemporalStoreError::Render)
}

/// Set the rows of `entity_id` staged in `staging` apart that the filters of
/// `compiled` leave out of the part held here.
///
/// # Errors
///
/// Returns [`TemporalStoreError`] when the statement cannot be rendered or fails.
pub(super) async fn set_filtered_rows_apart(
    tx: &mut PgConnection,
    staging: &HistoryBranch,
    entity_id: &Identifier,
    (compiled, names): (&CompiledTemporalQuery, &QueryNames),
    writes: &StagedWrites,
) -> Result<(), TemporalStoreError> {
    let left_out = set_filtered_apart(staging, entity_id, compiled, names, writes.joined(), writes.apart_write()).map_err(TemporalStoreError::Render)?;
    if let Some(statement) = left_out {
        statement.to_query().execute(tx).await?;
    }
    Ok(())
}

impl TemporalRepository {
    /// Set the local rows of `entity` staged in `staging` apart that do not meet
    /// `restriction`, once every part is merged.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a statement or a dictionary lookup fails, or
    /// a row does not read back.
    pub(super) async fn set_unmet_rows_apart(
        &self,
        tx: &mut PgConnection,
        staging: &HistoryBranch,
        entity: MergedEntity<'_>,
        (compiled, names): (&CompiledTemporalQuery, &QueryNames),
        restriction: EntityRestriction<'_>,
        writes: &StagedWrites,
    ) -> Result<(), TemporalError> {
        if let Some(statement) = unmet_rows_apart(staging, entity.entity_id, (compiled, names), restriction.truths(), writes)? {
            statement.to_query().execute(&mut *tx).await.map_err(TemporalStoreError::from)?;
        }
        let followed = names.attributes.keys_of(restriction.followed().into_iter().map(AttributeIri::as_str));
        if followed.is_empty() {
            return Ok(());
        }
        let read = followed_rows(entity.entity_id, (compiled, names), followed, writes)
            .to_query()
            .fetch_all(&mut *tx)
            .await
            .map_err(TemporalStoreError::from)?;
        let decoded = read.iter().map(decode_history_row).collect::<Result<Vec<_>, _>>()?;
        let names = self.names_behind(tx, &decoded).await?;
        let mut unmet = Vec::new();
        for (row, decoded) in read.iter().zip(decoded) {
            if !HeldInstance::whole(decoded.assemble(&names)?.row, InstanceRole::Aggregated)?.meets(restriction) {
                unmet.push(StagedRow::of(row)?);
            }
        }
        if !unmet.is_empty() {
            set_apart(&unmet, writes.apart_write())
                .to_query()
                .execute(tx)
                .await
                .map_err(TemporalStoreError::from)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
