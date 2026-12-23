//! Reading back what a Snapshot's branch holds while its capture goes on, and
//! taking an instance out of it (clause 5.16.1.4).
//!
//! A capture looks for the few instances of an Entity that one it is about to
//! store may be. Nothing has analysed the branch by then, so PostgreSQL has no
//! number of rows to plan by. Each condition is therefore a read of its own over
//! the one index that answers it, joined by `UNION ALL`: one filter over all of
//! them has it read the whole stream.

use crate::{
    error::TemporalStoreError,
    history_row_decode::{assembled_history, decode_attribute_name},
    history_row_identity::{decode_instance_identity, nullable_instant, required_column},
    repo::TemporalRepository,
    scope_history_read::decode_scope_history,
    sought_rows::{SoughtMoments, identity_conditions, moment_conditions, version_rows},
    stored_history_error::{HistoryColumn, HistoryTable},
    stored_instance_columns::generated_instance_id,
};
use andromeda_context_space::snapshot_target::SnapshotTarget;
use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, instance_identity::InstanceIdentity};
use andromeda_postgresql_branch::snapshot_schema;
use andromeda_postgresql_query::history_source::{HistoryBranch, HistoryOf};
use andromeda_postgresql_schema::{
    current::Entities,
    temporal::{AttributeHistory, TemporalAttributeStreams},
};
use andromeda_postgresql_seaquery::{
    branch::qualified,
    pg_array::{any, is_any_of},
    statement::Statement,
    statement_planning::StatementPlanning,
};
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use andromeda_postgresql_stored_values::resolved_names::ResolvedNames;
use andromeda_postgresql_temporal_query::{
    alias::{Ah, S},
    history::history_rows,
    scope_history::every_scope_event,
};
use andromeda_telemetry::statement::ObservedStatement;
use andromeda_temporal::{
    error::TemporalError,
    merged_instances::SoughtInstances,
    port::captured_history::CapturedHistory,
    staged_part::{StagedInstance, staged_event},
};
use async_trait::async_trait;
use sea_query::{Condition, DeleteStatement, DynIden, Expr, ExprTrait, Query, SelectStatement, SimpleExpr, UnionType};
use std::collections::HashSet;
use uuid::Uuid;

/// The schema of `branch`.
fn schema_of(branch: &SnapshotTarget) -> DynIden {
    snapshot_schema(branch.key(), branch.branch())
}

/// Whether `column` holds one of `values`, an array the index over the column is
/// searched by.
fn is_one_of(column: SimpleExpr, values: SimpleExpr) -> SimpleExpr {
    column.eq(any(values))
}

/// Whether a row is of one of the Attributes of `moments` and `instant` is one
/// of their instants, which the streams and the index over the instant are
/// searched by.
fn is_of_a_moment(instant: SimpleExpr, SoughtMoments { mut attributes, instants }: SoughtMoments) -> SimpleExpr {
    attributes.sort_unstable();
    attributes.dedup();
    is_any_of(Expr::col((Ah, HistoryGrain::AttributeNameKey)), attributes).and(is_one_of(instant, Expr::val(instants)))
}

/// The rows of `entity_id` in `branch` that meet any of `conditions`, each read
/// as `rows` builds it; `None` without a condition.
fn rows_meeting(
    branch: &SnapshotTarget,
    entity_id: &Identifier,
    conditions: Vec<Condition>,
    rows: fn(&HistoryBranch, &HistoryOf, Condition) -> SelectStatement,
) -> Option<SelectStatement> {
    let branch = HistoryBranch::recorded_in(schema_of(branch));
    let of = HistoryOf::Entity(Expr::val(entity_id.as_str()));
    conditions
        .into_iter()
        .map(|condition| rows(&branch, &of, condition))
        .reduce(|mut read, next| read.union(UnionType::All, next).take())
}

/// The removal of the instances `minted` of `entity_id` from `branch`, whose
/// streams stay: each instance is written again.
fn removal(branch: &SnapshotTarget, entity_id: &Identifier, minted: Vec<Uuid>) -> DeleteStatement {
    let schema = schema_of(branch);
    let entity = Query::select()
        .column(Entities::EntityKey)
        .from(qualified(Some(&schema), Entities::Table))
        .and_where(Expr::col(Entities::Id).eq(entity_id.as_str()))
        .take();
    let streams = Query::select()
        .column((S, TemporalAttributeStreams::StreamKey))
        .from(qualified(Some(&schema), TemporalAttributeStreams::Table).alias(S))
        .and_where(Expr::col((S, TemporalAttributeStreams::EntityKey)).in_subquery(entity))
        .take();
    Query::delete()
        .from_table(qualified(Some(&schema), AttributeHistory::Table))
        .and_where(Expr::col(AttributeHistory::StreamKey).in_subquery(streams))
        .and_where(is_any_of(Expr::col(AttributeHistory::GeneratedInstanceId), minted))
        .take()
}

#[async_trait]
impl CapturedHistory for TemporalRepository {
    async fn staged_instances(&self, branch: &SnapshotTarget, entity_id: &Identifier, sought: SoughtInstances) -> Result<Vec<StagedInstance>, TemporalError> {
        let SoughtInstances { identities, dated } = sought;
        let mut staged = Vec::new();
        let mut read_whole = HashSet::new();
        // clone: the dictionary is asked for the names the instances stay keyed by
        let attributes: Vec<AttributeName> = dated.keys().cloned().collect();
        let keys = if attributes.is_empty() {
            ResolvedNames::default()
        } else {
            self.attribute_names.lookup(&attributes).await.map_err(TemporalStoreError::from)?
        };
        if let Some(statement) = rows_meeting(branch, entity_id, moment_conditions(&dated, &keys, is_of_a_moment), history_rows) {
            let rows = self
                .execute_temporal_query(ObservedStatement::TemporalHistory, &statement, StatementPlanning::Cached)
                .await?;
            for row in &rows {
                read_whole.insert((decode_attribute_name(row)?, decode_instance_identity(row, HistoryTable::AttributeHistory)?));
            }
            let observations = assembled_history(&rows, self.attribute_names.as_ref(), self.entity_type_names.as_ref()).await?;
            for observation in observations {
                staged.push(StagedInstance::whole(observation.row)?);
            }
        }
        if let Some(statement) = rows_meeting(branch, entity_id, identity_conditions(identities, is_one_of), version_rows) {
            let rows = self
                .execute_temporal_query(ObservedStatement::TemporalHistory, &statement, StatementPlanning::Cached)
                .await?;
            for row in &rows {
                // An `instanceId` identifies an instance of its Attribute alone.
                let named = (decode_attribute_name(row)?, decode_instance_identity(row, HistoryTable::AttributeHistory)?);
                if read_whole.contains(&named) {
                    continue;
                }
                let (attribute_name, identity) = named;
                staged.push(StagedInstance::version(
                    attribute_name,
                    identity,
                    nullable_instant(row, HistoryColumn::ObservedAt)?,
                    nullable_instant(row, HistoryColumn::ModifiedAt)?,
                    required_column(row, HistoryTable::AttributeHistory, HistoryColumn::RecordedAt)?,
                )?);
            }
        }
        Ok(staged)
    }

    async fn staged_scope_events(&self, branch: &SnapshotTarget, entity_id: &Identifier) -> Result<Vec<InstanceDocument>, TemporalError> {
        let statement = every_scope_event(&HistoryBranch::recorded_in(schema_of(branch)), entity_id);
        let rows = self
            .execute_temporal_query(ObservedStatement::TemporalScopeHistory, &statement, StatementPlanning::Cached)
            .await?;
        decode_scope_history(&rows)?.into_iter().map(|event| staged_event(event.row)).collect()
    }

    async fn remove_staged_instances(&self, branch: &SnapshotTarget, entity_id: &Identifier, instances: &[InstanceIdentity]) -> Result<(), TemporalError> {
        let minted = instances.iter().filter_map(generated_instance_id).collect();
        removal(branch, entity_id, minted)
            .to_query()
            .execute(&self.pool)
            .await
            .map_err(TemporalStoreError::from)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        captured_history::{is_of_a_moment, is_one_of, removal, rows_meeting},
        sought_rows::{identity_conditions, moment_conditions, version_rows},
    };
    use andromeda_context_space::{snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, instance_identity::InstanceIdentity, time_prop::TimeProp};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use chrono::{DateTime, Utc};
    use std::collections::HashMap;
    use uuid::Uuid;

    fn branch() -> SnapshotTarget {
        let key = SnapshotKey::try_from(5).expect("a positive key");
        SnapshotTarget::staging(key, "urn:ngsi-ld:Snapshot:s".parse().expect("a valid identifier"))
    }

    fn vehicle() -> Identifier {
        "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier")
    }

    fn at(hour: u32) -> DateTime<Utc> {
        format!("2030-01-01T{hour:02}:00:00Z").parse().expect("an instant")
    }

    /// Each column is a read of its own: PostgreSQL knows nothing of a branch that
    /// is being captured, and reads whole streams for an `OR` of two.
    #[test]
    fn what_a_branch_holds_is_read_by_one_index_at_a_time() {
        let verbatim = InstanceIdentity::from_identifier("urn:i:x".parse().expect("an identifier"));
        let identities = vec![InstanceIdentity::Generated(Uuid::from_u128(7)), verbatim];
        let versions = rows_meeting(&branch(), &vehicle(), identity_conditions(identities, is_one_of), version_rows);
        assert_statement_snapshot!(
            "captured-history-what-a-branch-holds-is-read-by-one-index-at-a-time-versions",
            versions.expect("two identities to look for")
        );
        let speed: AttributeName = "https://example.com/speed".parse().expect("an Attribute");
        let keys = ResolvedNames::from_pairs([(speed.clone(), AttributeNameKey::from(7))]);
        let dated = HashMap::from([(speed, [(TimeProp::Observed, at(8)), (TimeProp::Created, at(9))].into())]);
        let moments = rows_meeting(&branch(), &vehicle(), moment_conditions(&dated, &keys, is_of_a_moment), version_rows);
        assert_statement_snapshot!(
            "captured-history-what-a-branch-holds-is-read-by-one-index-at-a-time-moments",
            moments.expect("two moments to look for")
        );
        assert!(rows_meeting(&branch(), &vehicle(), moment_conditions(&HashMap::new(), &keys, is_of_a_moment), version_rows).is_none());
    }

    #[test]
    fn an_instance_is_taken_out_of_the_streams_of_its_entity() {
        assert_statement_snapshot!(
            "captured-history-an-instance-is-taken-out-of-the-streams-of-its-entity",
            removal(&branch(), &vehicle(), vec![Uuid::from_u128(7), Uuid::from_u128(8)])
        );
    }
}
