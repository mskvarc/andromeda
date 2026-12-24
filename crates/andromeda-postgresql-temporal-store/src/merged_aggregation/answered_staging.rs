//! Settling the instances the sources answered with the copied local rows, and
//! staging those that stand beside what is left of them.

use crate::{
    error::TemporalStoreError,
    intent_application::{intent_source::IntentSource, record_history_in_tx},
    merged_aggregation::{
        StagedWrites,
        held_versions::{StagedRoles, take_out},
        staged_key,
        staging_statements::{stage_stream, staged_streams, temporary_schema},
    },
    query_names_resolution::value_keys,
    repo::TemporalRepository,
    stored_catalog_error::StoredCatalogError,
    temporal_entry_record::{
        TemporalIntentRecord,
        answered_entry::{AnsweredInstance, AnsweredReading},
    },
    temporal_store_invariant::TemporalStoreInvariant,
};
use andromeda_context_commit::write_record::WriteRecord;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::TemporalHistoryRow;
use andromeda_ngsi_ld_query::{dataset_selector::DatasetFilter, temporal::compiled::CompiledTemporalQuery};
use andromeda_postgresql_attribute_instance::{name_keys::MentionedNames, name_resolution::resolve_mentioned};
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_postgresql_stored_values::dataset_key::DatasetKey;
use andromeda_temporal::{
    error::TemporalError,
    merged_instances::{AnsweredInstances, MergedInstances},
    merged_parts::{LocalPart, MergedEntity},
};
use sqlx::{PgConnection, Row};
use std::collections::HashSet;

/// One stream grain: an attribute and a `datasetId`.
type Grain = (AttributeName, Option<Identifier>);

impl TemporalRepository {
    /// Settle `answered` with the copied local rows, take out the ones another
    /// version stands in place of, and stage the answered instances that stand
    /// as `writes` says: apart those that do not meet the restriction of `entity`,
    /// and the deletions of an attribute that keys the groups. Answers why an
    /// answered instance was left out, when one was.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a statement or a dictionary lookup fails,
    /// or a local row does not read back.
    pub(super) async fn stage_answered(
        &self,
        tx: &mut PgConnection,
        entity: MergedEntity<'_>,
        compiled: &CompiledTemporalQuery,
        answered: AnsweredInstances,
        writes: &StagedWrites,
    ) -> Result<Option<TemporalError>, TemporalError> {
        if answered.is_empty() {
            return Ok(None);
        }
        let datasets = DatasetFilter::from_selectors(&compiled.instances.dataset_id_filter);
        let roles = StagedRoles {
            apart: writes.apart.write_id().as_uuid(),
            datasets: &datasets,
        };
        let (staged, held) = match entity.local {
            LocalPart::Excluded => (Vec::new(), Vec::new()),
            LocalPart::Included | LocalPart::KeysAlone(_) => self.held_among_staged(tx, entity.entity_id, answered.sought(), roles).await?,
        };
        let MergedInstances {
            displaced,
            aggregated,
            mut keys,
            deletions,
            refusal,
        } = answered.settle(held, entity.restriction, writes.joining.recorded_at());
        let keys_groups = |row: &TemporalHistoryRow| value_keys(compiled).any(|key| key.reading.attribute().as_str() == row.attribute_name.as_str());
        keys.extend(deletions.into_iter().filter(keys_groups));
        let keys = keys;
        let displaced: Vec<_> = displaced.into_iter().filter_map(|position| staged.get(position).copied()).collect();
        if !displaced.is_empty() {
            take_out(&displaced).to_query().execute(&mut *tx).await.map_err(TemporalStoreError::from)?;
        }
        let reading = AnsweredReading::of(&compiled.representation.aggr_methods, value_keys(compiled));
        self.stage_rows(tx, entity, [(&writes.joining, &aggregated), (&writes.apart, &keys)], &reading)
            .await?;
        Ok(refusal)
    }

    /// Stage the answered rows of each of `parts` under its write, in streams of
    /// their own where the branch holds none of their grain, each holding what
    /// `reading` reads of it.
    ///
    /// The rows are recorded by the statement that records every history row,
    /// as the entries of one intent of the entity.
    async fn stage_rows(
        &self,
        tx: &mut PgConnection,
        entity: MergedEntity<'_>,
        parts: [(&WriteRecord, &Vec<TemporalHistoryRow>); 2],
        reading: &AnsweredReading<'_>,
    ) -> Result<(), TemporalStoreError> {
        let parts = parts.map(|(write, rows)| (write, rows.iter().map(|row| reading.read(row)).collect::<Vec<AnsweredInstance<'_>>>()));
        let rows = || parts.iter().flat_map(|(_, instances)| instances);
        if rows().next().is_none() {
            return Ok(());
        }
        let mut mentioned = MentionedNames::default();
        for instance in rows() {
            instance.mention(&mut mentioned);
        }
        let keys = resolve_mentioned(&mut *tx, mentioned, self.entity_type_names.as_ref(), self.attribute_names.as_ref()).await?;
        let entity_key = self.staged_entity(tx, entity).await?;
        let streams = read_staged_streams(tx).await?;
        let first_position = streams.len().saturating_add(1);
        let missing: HashSet<(&AttributeName, Option<&Identifier>)> = rows()
            .map(AnsweredInstance::grain)
            .filter(|(name, dataset_id)| {
                !streams
                    .iter()
                    .any(|(staged, staged_dataset)| staged == *name && staged_dataset.as_ref() == *dataset_id)
            })
            .collect();
        for (position, (name, dataset_id)) in missing.into_iter().enumerate() {
            let name_key = keys
                .attribute(name)
                .ok_or_else(|| TemporalStoreInvariant::AttributeNameUnresolved(name.clone()))?; // clone: the error outlives the borrowed attribute name it failed on.
            stage_stream(staged_key(first_position.saturating_add(position)), entity_key, name_key.get(), dataset_id)?
                .to_query()
                .execute(&mut *tx)
                .await?;
        }
        for (write, instances) in &parts {
            if instances.is_empty() {
                continue;
            }
            let entries = instances
                .iter()
                .map(|instance| instance.record(&keys))
                .collect::<Result<Vec<_>, TemporalStoreError>>()?;
            let intents = [TemporalIntentRecord::reaching(String::from(entity.entity_id.as_str()), Vec::new(), 0, entries)];
            let source = IntentSource::Bound {
                record: write,
                intents: &intents,
                established: &[],
            };
            record_history_in_tx(tx, &source, &temporary_schema()).await?;
        }
        Ok(())
    }
}

/// The grains the staging holds a stream of.
async fn read_staged_streams(tx: &mut PgConnection) -> Result<HashSet<Grain>, TemporalStoreError> {
    staged_streams()
        .to_query()
        .fetch_all(tx)
        .await?
        .iter()
        .map(|row| {
            let name = row
                .try_get::<String, _>(0)?
                .parse::<AttributeName>()
                .map_err(StoredCatalogError::AttributeName)?;
            let dataset_id = DatasetKey::stored(row.try_get::<&str, _>(1)?)
                .dataset_id()
                .map_err(StoredCatalogError::StreamDatasetId)?;
            Ok((name, dataset_id))
        })
        .collect()
}
