//! Aggregating one entity over its local instances and the instances Context
//! Sources answered for the rest of it (clauses 4.5.19 and 5.7.4.4).
//!
//! Clause 5.7.4.4 renders an entity held in several parts with the "aggregated
//! values of Attribute instances" of the aggregated entity. The aggregation
//! semantics of clause 4.5.19 live in one statement, so the merged instances
//! are put where that statement reads: in one transaction, temporary copies of
//! the temporal catalogue, the stream catalogue and the history take the
//! entity's local rows, the ones an answered instance may be are read back and
//! settled with the answers by the rule that merges a listing, the rows
//! displaced leave, the answered instances that stand join, the rows the filters
//! leave out of the merged entity are set apart, and the aggregation statement
//! runs against what is left. Where the Scope in force keys the
//! groups, the Scope events held here and the answered ones are staged beside
//! them. The copies drop when the transaction commits; what lasts is only the
//! dictionary names the answered attributes, types and datatypes were interned
//! under, which the transaction commits so no cache holds a key the database
//! rolled back.

/// Settling the answered instances with the copied ones, and staging those that stand.
mod answered_staging;
/// Copying the part of the history a branch holds.
mod copied_history;
/// The staged local rows an answered instance may be.
mod held_versions;
/// Setting apart the staged local rows the filters leave out.
mod left_out;
/// Staging the Scope history the groups are keyed by.
mod staged_scope;
/// The staging tables, and the entity and streams the history is staged under.
mod staging_statements;

use crate::{
    aggregation_rows_read::{decode_aggregation_rows, decode_group_spans, group_by_name},
    error::TemporalStoreError,
    merged_aggregation::{
        copied_history::{CopiedHistory, copy_history, source_branch},
        left_out::set_filtered_rows_apart,
        staging_statements::{
            branch_schema,
            copy_entity,
            copy_streams,
            queued_grains,
            stage_entity,
            stage_stream,
            staged_entity_key,
            staging_tables,
            temporary_schema,
        },
    },
    query_names_resolution::value_keys,
    reader::neutral_attribute_shape,
    repo::TemporalRepository,
    stored_attribute_shape::StoredAttributeShape,
    stored_catalog_error::StoredCatalogError,
};
use andromeda_context_commit::write_record::WriteRecord;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName};
use andromeda_ngsi_ld_query::temporal::compiled::CompiledTemporalQuery;
use andromeda_postgresql_branch::schema_iden;
use andromeda_postgresql_query::history_source::HistoryBranch;
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{command::Command, statement::Statement, transaction::TransactionStart};
use andromeda_postgresql_stored_values::dataset_key::DatasetKey;
use andromeda_postgresql_temporal_query::{
    aggregation_group::AggregationGroupSpan,
    alias::Ah,
    merged_aggregation::{build_merged_aggregation_query, instances_to_merge},
};
use andromeda_temporal::{
    error::TemporalError,
    group_naming::{GroupNaming, NamedGroups},
    merged_instances::AnsweredInstances,
    merged_parts::{LocalPart, MergedEntity},
    port::history_reader::{MergedAggregationOutcome, RecordedAttributeShape},
};
use chrono::Utc;
use sea_query::{DynIden, Expr, ExprTrait, SimpleExpr};
use sqlx::{PgConnection, Row};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

/// The key the staging counts its own catalogue and stream keys down from:
/// far past every key an identity sequence assigns, so a staged key never
/// meets a copied one.
const STAGED_KEY_CEILING: i64 = i64::MAX;

/// The writes the history is staged under.
pub(crate) struct StagedWrites {
    /// The write of the answered instances that are aggregated.
    joining: WriteRecord,
    /// The write of every row that is read and not aggregated, local ones
    /// included.
    apart: WriteRecord,
}

impl StagedWrites {
    /// Two writes of now.
    fn mint() -> StagedWrites {
        let now = Utc::now();
        StagedWrites {
            joining: WriteRecord::mint(now),
            apart: WriteRecord::mint(now),
        }
    }

    /// The write identity of every row that is not aggregated.
    fn apart_write(&self) -> SimpleExpr {
        Expr::val(self.apart.write_id().as_uuid())
    }

    /// Whether a staged row is among the merged instances.
    fn joined(&self) -> SimpleExpr {
        Expr::col((Ah, AttributeHistory::WriteId)).ne(self.apart.write_id().as_uuid())
    }

    /// Whether a staged row is among the merged instances and held here. An
    /// answered one is staged with no more than the aggregation reads of it, so
    /// no filter can be read over its row.
    fn held_here(&self) -> SimpleExpr {
        self.joined()
            .and(Expr::col((Ah, AttributeHistory::WriteId)).ne(self.joining.write_id().as_uuid()))
    }
}

impl TemporalRepository {
    /// Aggregate `entity` over `answered`, together with its local instances
    /// when its local part includes them, or with those of its value keys when
    /// it names them alone, the groups named as `naming` names them.
    ///
    /// The history is settled and staged once. A vocabulary term and another
    /// value that name one group of a period are aggregated again over what is
    /// staged, those terms grouped by their name.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a staging statement fails, a local row
    /// does not read back, a dictionary name cannot be interned, or the
    /// aggregation refuses or does not read back.
    pub(crate) async fn merged_entity_aggregation(
        &self,
        target: &ContextTarget,
        entity: MergedEntity<'_>,
        compiled: &CompiledTemporalQuery,
        answered: AnsweredInstances,
        naming: GroupNaming<'_>,
    ) -> Result<MergedAggregationOutcome, TemporalError> {
        let mut tx = self.reads.begin(&TransactionStart::default()).await.map_err(TemporalStoreError::from)?;
        let snapshot = schema_iden(target);
        let branch = branch_schema(snapshot.clone()); // clone: the branch names every relation, and its absence says which history is copied
        for statement in staging_tables(&branch) {
            statement.to_query().execute(&mut *tx).await.map_err(TemporalStoreError::from)?;
        }
        let writes = StagedWrites::mint();
        self.copy_local_part(&mut tx, snapshot.as_ref(), entity, compiled, &writes).await?;
        let of_the_scope = self.stage_scope(&mut tx, snapshot.as_ref(), entity, compiled, &answered, &writes).await?;
        let refusal = self.stage_answered(&mut tx, entity, compiled, answered, &writes).await?.or(of_the_scope);
        // An attribute only a source holds may be interned by this very
        // transaction, where no other connection sees its key yet.
        let names = self.resolve_query_names_on(&mut tx, compiled).await?;
        let staging = staging_of(snapshot.as_ref());
        if let (LocalPart::Included, Some(restriction)) = (entity.local, entity.restriction) {
            self.set_unmet_rows_apart(&mut tx, &staging, entity, (compiled, &names), restriction, &writes)
                .await?;
        }
        let mut compiled = Cow::Borrowed(compiled);
        let (spans, periods) = loop {
            let statement = build_merged_aggregation_query(&staging, entity.entity_id, &compiled, &names, writes.joined());
            let pg_rows = statement.to_query().fetch_all(&mut *tx).await.map_err(TemporalStoreError::from)?;
            let spans = decode_group_spans(&pg_rows)?;
            match decode_aggregation_rows(&pg_rows, &spans, entity.entity_id, &compiled).map(|rows| naming.name(rows)) {
                Ok(NamedGroups::ReadAlike(terms)) => group_by_name(compiled.to_mut(), terms),
                Ok(NamedGroups::Named(periods)) => break (spans, Ok(periods)),
                Err(error) => break (spans, Err(error)),
            }
        };
        tx.commit().await.map_err(TemporalStoreError::from)?;
        Ok(MergedAggregationOutcome {
            periods,
            shapes: aggregated_shapes(spans),
            refusal,
        })
    }

    /// Copy what the aggregation `compiled` states reads of the part of
    /// `entity` the branch `snapshot` names holds into the staging: its
    /// catalogue row, its streams, together with the ones its queued entries
    /// extend on the live branch, and the history. A part narrowed on its own
    /// joins the others without the rows `q` and the geo-query leave out, which
    /// are set apart.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a dictionary lookup or a statement fails.
    async fn copy_local_part(
        &self,
        tx: &mut PgConnection,
        snapshot: Option<&DynIden>,
        entity: MergedEntity<'_>,
        compiled: &CompiledTemporalQuery,
        writes: &StagedWrites,
    ) -> Result<(), TemporalError> {
        let names = self.resolve_query_names_on(tx, compiled).await?;
        let keys = names.attributes.keys_of(value_keys(compiled).map(|key| key.reading.attribute().as_str()));
        let Some(copied) = CopiedHistory::of(entity.local, instances_to_merge(compiled, &names), compiled, keys) else {
            return Ok(());
        };
        self.copy_part(tx, snapshot, entity, copied, writes).await?;
        if entity.local == LocalPart::Included && entity.restriction.is_none() {
            set_filtered_rows_apart(tx, &staging_of(snapshot), entity.entity_id, (compiled, &names), writes).await?;
        }
        Ok(())
    }

    /// Copy the catalogue row and the streams of `entity`, and the rows `copied`
    /// names, as [`copy_local_part`](Self::copy_local_part) says.
    async fn copy_part(
        &self,
        tx: &mut PgConnection,
        snapshot: Option<&DynIden>,
        entity: MergedEntity<'_>,
        copied: CopiedHistory,
        writes: &StagedWrites,
    ) -> Result<(), TemporalStoreError> {
        let branch = branch_schema(snapshot.cloned()); // clone: the statements own the schema they name
        copy_entity(&branch, entity.entity_id)?.to_query().execute(&mut *tx).await?;
        copy_streams(&branch)?.to_query().execute(&mut *tx).await?;
        if snapshot.is_none() {
            self.stage_queued_streams(tx, entity).await?;
        }
        copy_history(snapshot, entity.entity_id, copied, writes.apart.write_id().as_uuid())?
            .to_query()
            .execute(tx)
            .await?;
        Ok(())
    }

    /// Stage a stream for every grain the live branch's queued entries of the
    /// entity extend that no recorded stream holds, so the copied history
    /// lands those entries too.
    async fn stage_queued_streams(&self, tx: &mut PgConnection, entity: MergedEntity<'_>) -> Result<(), TemporalStoreError> {
        let grains = queued_grains(entity.entity_id).to_query().fetch_all(&mut *tx).await?;
        if grains.is_empty() {
            return Ok(());
        }
        let entity_key = self.staged_entity(tx, entity).await?;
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
    pub(super) async fn staged_entity(&self, tx: &mut PgConnection, entity: MergedEntity<'_>) -> Result<i64, TemporalStoreError> {
        if let Some(row) = staged_entity_key().to_query().fetch_all(&mut *tx).await?.first() {
            return Ok(row.try_get::<i64, _>(0)?);
        }
        let entity_types: &[EntityTypeName] = entity.entity_types;
        let type_keys = self.entity_type_names.resolve_or_create(&mut *tx, entity_types).await?;
        let type_keys: Vec<i32> = entity_types.iter().filter_map(|name| type_keys.get(name)).map(|key| key.get()).collect();
        let key = staged_key(0);
        stage_entity(key, entity.entity_id, type_keys, Utc::now())?.to_query().execute(&mut *tx).await?;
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

/// The staged copies of the branch `snapshot` names, `None` for the live one,
/// whose Linked Entities stay where they are.
fn staging_of(snapshot: Option<&DynIden>) -> HistoryBranch {
    HistoryBranch::recorded_in(temporary_schema()).linking_to(source_branch(snapshot))
}

/// The staged key `position` places below the ceiling.
fn staged_key(position: usize) -> i64 {
    STAGED_KEY_CEILING.saturating_sub(i64::try_from(position).unwrap_or(i64::MAX))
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
