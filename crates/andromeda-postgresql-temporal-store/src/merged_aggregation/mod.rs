//! Aggregating one entity over its local instances and the instances Context
//! Sources answered for the rest of it (clauses 4.5.19 and 5.7.4.4).
//!
//! Clause 5.7.4.4 renders an entity held in several parts with the "aggregated
//! values of Attribute instances" of the aggregated entity. The aggregation
//! semantics of clause 4.5.19 live in one statement, so the merged instances
//! are put where that statement reads: in one transaction, temporary copies of
//! the temporal catalogue, the stream catalogue and the history take the
//! entity's local rows and the answered ones, and the unchanged aggregation
//! statement runs against them. The copies drop when the transaction commits;
//! what lasts is only the dictionary names the answered attributes, types and
//! datatypes were interned under, which the transaction commits so no cache
//! holds a key the database rolled back.

/// The statements that stage the history.
mod staging_statements;

use crate::{
    aggregation_rows_read::{decode_aggregation_rows, decode_group_spans},
    error::TemporalStoreError,
    intent_application::{intent_source::IntentSource, record_history_in_tx},
    merged_aggregation::staging_statements::{
        CopiedHistory,
        branch_schema,
        copy_entity,
        copy_history,
        copy_streams,
        drop_restated_instances,
        queued_grains,
        stage_entity,
        stage_stream,
        staged_entity_key,
        staged_streams,
        staging_tables,
        temporary_schema,
    },
    query_names_resolution::value_keys,
    reader::neutral_attribute_shape,
    repo::TemporalRepository,
    stored_attribute_shape::StoredAttributeShape,
    stored_catalog_error::StoredCatalogError,
    temporal_entry_record::{
        TemporalIntentRecord,
        answered_entry::{AnsweredInstance, AnsweredReading},
    },
    temporal_store_invariant::TemporalStoreInvariant,
};
use andromeda_context_commit::write_record::WriteRecord;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::TemporalHistoryRow;
use andromeda_ngsi_ld_query::temporal::compiled::CompiledTemporalQuery;
use andromeda_postgresql_attribute_instance::{name_keys::MentionedNames, name_resolution::resolve_mentioned};
use andromeda_postgresql_branch::schema_iden;
use andromeda_postgresql_query::history_source::HistoryBranch;
use andromeda_postgresql_seaquery::{command::Command, statement::Statement, transaction::TransactionStart};
use andromeda_postgresql_stored_values::dataset_key::DatasetKey;
use andromeda_postgresql_temporal_query::{aggregation_group::AggregationGroupSpan, history::build_temporal_history_query, stream_bound::StreamBound};
use andromeda_temporal::{
    error::TemporalError,
    merged_parts::LocalPart,
    port::history_reader::{MergedAggregationOutcome, RecordedAttributeShape},
    value_keys::KeyInstances,
};
use chrono::Utc;
use sea_query::DynIden;
use sqlx::{PgConnection, Row};
use std::{
    collections::{HashMap, HashSet},
    slice,
};

/// The key the staging counts its own catalogue and stream keys down from:
/// far past every key an identity sequence assigns, so a staged key never
/// meets a copied one.
const STAGED_KEY_CEILING: i64 = i64::MAX;

/// One stream grain: an attribute and a `datasetId`.
type Grain = (AttributeName, Option<Identifier>);

impl TemporalRepository {
    /// Aggregate `entity_id` over `answered`, together with its local
    /// instances when `local` includes them, or with those of its value keys
    /// when it names them alone.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a staging statement fails, a dictionary
    /// name cannot be interned, or the aggregation refuses or does not read
    /// back.
    pub(crate) async fn merged_entity_aggregation(
        &self,
        target: &ContextTarget,
        entity_id: &Identifier,
        local: LocalPart,
        entity_types: &[EntityTypeName],
        compiled: &CompiledTemporalQuery,
        answered: &[TemporalHistoryRow],
    ) -> Result<MergedAggregationOutcome, TemporalError> {
        let mut tx = self.reads.begin(&TransactionStart::default()).await.map_err(TemporalStoreError::from)?;
        let branch = branch_schema(schema_iden(target));
        for statement in staging_tables(&branch) {
            statement.to_query().execute(&mut *tx).await.map_err(TemporalStoreError::from)?;
        }
        if let Some(copied) = self.copied_history(&mut tx, local, compiled).await? {
            self.copy_local_part(&mut tx, target, &branch, (entity_id, entity_types), copied).await?;
        }
        let reading = AnsweredReading::of(&compiled.representation.aggr_methods, value_keys(compiled));
        self.stage_answered(&mut tx, entity_id, entity_types, answered, &reading).await?;
        // An attribute only a source holds may be interned by this very
        // transaction, where no other connection sees its key yet.
        let names = self.resolve_query_names_on(&mut tx, compiled).await?;
        let statement = build_temporal_history_query(
            &HistoryBranch::recorded_in(temporary_schema()),
            slice::from_ref(entity_id),
            compiled,
            &names,
            StreamBound::OwnEdge,
        )
        .map_err(TemporalStoreError::Render)?;
        let pg_rows = statement.to_query().fetch_all(&mut *tx).await.map_err(TemporalStoreError::from)?;
        let spans = decode_group_spans(&pg_rows)?;
        let periods = decode_aggregation_rows(&pg_rows, &spans, entity_id, compiled);
        tx.commit().await.map_err(TemporalStoreError::from)?;
        Ok(MergedAggregationOutcome {
            periods,
            shapes: aggregated_shapes(spans),
        })
    }

    /// What the aggregation `compiled` states reads of the local history of
    /// an entity whose local part is `local`; `None` when it reads nothing.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the dictionary lookup of a key fails.
    async fn copied_history(&self, tx: &mut PgConnection, local: LocalPart, compiled: &CompiledTemporalQuery) -> Result<Option<CopiedHistory>, TemporalError> {
        let instances = match local {
            LocalPart::Excluded => return Ok(None),
            LocalPart::Included if compiled.representation.format.is_grouped() => return Ok(Some(CopiedHistory::Whole)),
            LocalPart::Included => {
                return Ok(Some(CopiedHistory::Window {
                    timeproperty: compiled.window.timeproperty,
                    interval: compiled.window.interval,
                }));
            }
            LocalPart::KeysAlone(instances) => instances,
        };
        let before = match (instances, compiled.window.in_effect_start()) {
            (KeyInstances::Every, _) => None,
            (KeyInstances::BeforeTheWindow, None) => return Ok(None),
            (KeyInstances::BeforeTheWindow, Some(start)) => Some((compiled.window.timeproperty, start)),
        };
        let names = self.resolve_query_names_on(tx, compiled).await?;
        let attributes = names.attributes.keys_of(value_keys(compiled).map(|key| key.reading.attribute().as_str()));
        Ok((!attributes.is_empty()).then_some(CopiedHistory::Keys { attributes, before }))
    }

    /// Copy the catalogue row of the entity named and typed as `entity` says,
    /// its streams and the history `copied` names from `target` into the
    /// staging, together with the streams its queued entries extend on the live
    /// branch.
    async fn copy_local_part(
        &self,
        tx: &mut PgConnection,
        target: &ContextTarget,
        branch: &DynIden,
        (entity_id, entity_types): (&Identifier, &[EntityTypeName]),
        copied: CopiedHistory,
    ) -> Result<(), TemporalStoreError> {
        let snapshot = schema_iden(target);
        copy_entity(branch, entity_id)?.to_query().execute(&mut *tx).await?;
        copy_streams(branch)?.to_query().execute(&mut *tx).await?;
        if snapshot.is_none() {
            self.stage_queued_streams(tx, entity_id, entity_types).await?;
        }
        copy_history(snapshot.as_ref(), entity_id, copied)?.to_query().execute(tx).await?;
        Ok(())
    }

    /// Stage the answered rows beside the copied local ones, in streams of
    /// their own where the branch holds none of their grain, and drop the
    /// answered instances a local row already carries.
    ///
    /// The rows are recorded by the statement that records every history row,
    /// as the entries of one intent of the entity under a write of their own,
    /// each holding what `reading` reads of it.
    async fn stage_answered(
        &self,
        tx: &mut PgConnection,
        entity_id: &Identifier,
        entity_types: &[EntityTypeName],
        answered: &[TemporalHistoryRow],
        reading: &AnsweredReading<'_>,
    ) -> Result<(), TemporalStoreError> {
        let answered = distinct_instances(answered);
        if answered.is_empty() {
            return Ok(());
        }
        let instances: Vec<AnsweredInstance<'_>> = answered.iter().map(|row| reading.read(row)).collect();
        let mut mentioned = MentionedNames::default();
        for instance in &instances {
            instance.mention(&mut mentioned);
        }
        let keys = resolve_mentioned(&mut *tx, mentioned, self.entity_type_names.as_ref(), self.attribute_names.as_ref()).await?;
        let entity_key = self.staged_entity(tx, entity_id, entity_types).await?;
        let streams = read_staged_streams(tx).await?;
        let first_position = streams.len().saturating_add(1);
        let missing: HashSet<(&AttributeName, Option<&Identifier>)> = answered
            .iter()
            .map(|row| (&row.attribute_name, row.dataset_id.as_ref()))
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
        let entries = instances
            .iter()
            .map(|instance| instance.record(&keys))
            .collect::<Result<Vec<_>, TemporalStoreError>>()?;
        let staged = WriteRecord::mint(Utc::now());
        let intents = [TemporalIntentRecord::reaching(String::from(entity_id.as_str()), Vec::new(), 0, entries)];
        record_history_in_tx(
            tx,
            &IntentSource::Bound {
                record: &staged,
                intents: &intents,
                established: &[],
            },
            &temporary_schema(),
        )
        .await?;
        drop_restated_instances(staged.write_id().as_uuid()).to_query().execute(tx).await?;
        Ok(())
    }

    /// Stage a stream for every grain the live branch's queued entries of the
    /// entity extend that no recorded stream holds, so the copied history
    /// lands those entries too.
    async fn stage_queued_streams(&self, tx: &mut PgConnection, entity_id: &Identifier, entity_types: &[EntityTypeName]) -> Result<(), TemporalStoreError> {
        let grains = queued_grains(entity_id).to_query().fetch_all(&mut *tx).await?;
        if grains.is_empty() {
            return Ok(());
        }
        let entity_key = self.staged_entity(tx, entity_id, entity_types).await?;
        for (position, grain) in grains.iter().enumerate() {
            let attribute_name_key: i32 = grain.try_get(0)?;
            let dataset_id = DatasetKey::stored(grain.try_get::<&str, _>(1)?)
                .dataset_id()
                .map_err(StoredCatalogError::StreamDatasetId)?;
            stage_stream(staged_key(position.saturating_add(1)), entity_key, attribute_name_key, dataset_id.as_ref())?
                .to_query()
                .execute(&mut *tx)
                .await?;
        }
        Ok(())
    }

    /// The staged catalogue key of the entity: its copied local one, or one
    /// staged for an entity this branch holds none of.
    async fn staged_entity(&self, tx: &mut PgConnection, entity_id: &Identifier, entity_types: &[EntityTypeName]) -> Result<i64, TemporalStoreError> {
        if let Some(row) = staged_entity_key().to_query().fetch_all(&mut *tx).await?.first() {
            return Ok(row.try_get::<i64, _>(0)?);
        }
        let type_keys = self.entity_type_names.resolve_or_create(&mut *tx, entity_types).await?;
        let type_keys: Vec<i32> = entity_types.iter().filter_map(|name| type_keys.get(name)).map(|key| key.get()).collect();
        let key = staged_key(0);
        stage_entity(key, entity_id, type_keys, Utc::now())?.to_query().execute(&mut *tx).await?;
        Ok(key)
    }
}

/// The shapes the groups of `spans` were aggregated over, by attribute.
///
/// A group whose aggregates stand holds one family and one value shape, so its
/// two extremes are every shape in it. One of several is refused whatever lies
/// between them.
fn aggregated_shapes(spans: Vec<AggregationGroupSpan>) -> HashMap<AttributeName, HashSet<RecordedAttributeShape>> {
    let mut shapes: HashMap<AttributeName, HashSet<RecordedAttributeShape>> = HashMap::new();
    for span in spans {
        let extremes = [
            (span.families.lowest, span.value_shapes.lowest),
            (span.families.highest, span.value_shapes.highest),
        ];
        shapes
            .entry(span.attribute_name)
            .or_default()
            .extend(extremes.map(|(kind, shape)| neutral_attribute_shape(StoredAttributeShape { kind, shape })));
    }
    shapes
}

/// The staged key `position` places below the ceiling.
fn staged_key(position: usize) -> i64 {
    STAGED_KEY_CEILING.saturating_sub(i64::try_from(position).unwrap_or(i64::MAX))
}

/// The answered rows, each `instanceId` once: one answer may list it twice.
fn distinct_instances(answered: &[TemporalHistoryRow]) -> Vec<&TemporalHistoryRow> {
    let mut seen = HashSet::new();
    answered
        .iter()
        .filter(|row| seen.insert((&row.attribute_name, &row.dataset_id, &row.instance)))
        .collect()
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

#[cfg(test)]
mod tests {
    use crate::merged_aggregation::aggregated_shapes;
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType};
    use andromeda_postgresql_stored_values::{attribute_kind::AttributeKind, recorded_shape::RecordedShape};
    use andromeda_postgresql_temporal_query::aggregation_group::{AggregationGroupSpan, CodeSpan, ObservedUnits};
    use andromeda_temporal::port::history_reader::{RecordedAttributeShape, RecordedValueKind};
    use pretty_assertions::assert_eq;
    use std::collections::{HashMap, HashSet};

    fn name(term: &str) -> AttributeName {
        format!("https://example.com/{term}").parse().expect("a valid attribute name")
    }

    /// One group of the Property `term` whose values are of `shape`.
    fn group(term: &str, shape: RecordedShape) -> AggregationGroupSpan {
        AggregationGroupSpan {
            attribute_name: name(term),
            units: ObservedUnits::Uniform(None),
            families: CodeSpan {
                lowest: AttributeKind::Property,
                highest: AttributeKind::Property,
            },
            value_shapes: CodeSpan { lowest: shape, highest: shape },
        }
    }

    /// Clause 5.7.4.4 judges an attribute over every period, so the shapes its
    /// periods hold gather under its one name.
    #[test]
    fn the_shapes_of_every_period_gather_under_their_attribute() {
        let shapes = aggregated_shapes(vec![
            group("level", RecordedShape::Number),
            group("level", RecordedShape::String),
            group("level", RecordedShape::Number),
            group("tags", RecordedShape::Array),
        ]);
        let of = |kinds: &[RecordedValueKind]| -> HashSet<RecordedAttributeShape> {
            kinds
                .iter()
                .map(|kind| RecordedAttributeShape {
                    family: AttributeType::Property,
                    value_kind: *kind,
                })
                .collect()
        };
        assert_eq!(
            shapes,
            HashMap::from([
                (name("level"), of(&[RecordedValueKind::Number, RecordedValueKind::String])),
                (name("tags"), of(&[RecordedValueKind::Array])),
            ])
        );
    }
}
