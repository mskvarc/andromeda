//! The reads that let a deletion skip assembling the state it removes.
//!
//! The outline is read from the narrowest columns that hold it: the search
//! row names the entity's types and scopes, the identity row its version, and
//! each `current_attributes` row the name, `datasetId` and family of one
//! attribute instance, without its value or sub-attributes. The watcher probe
//! asks the branch's subscription relation, which every replica sharing the
//! database reads alike.

use crate::{
    entity::{
        dictionary_join::{AttributeNameRow, join_attribute_name},
        entity_types::{Search, entity_types_statement},
        mapper::{stored_attribute_family, stored_attribute_name, stored_type_name},
        repo::EntityRepository,
        stored_entity_error::StoredEntityError,
    },
    error::ContextStoreError,
    subscription_store::trigger_code::stored_trigger,
};
use andromeda_context_commit::entity_version::EntityVersion;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::deletion_outline::{DeletionOutline, DeletionWatchers};
use andromeda_ngsi_ld_entity::reads::attribute_instance_key::AttributeInstanceKey;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, scope::presence::ScopePresence};
use andromeda_ngsi_ld_model::notification::{NotificationTrigger, effective_notification_triggers};
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_pool::{idle_checkout::read_idle, pool_share::PoolLane};
use andromeda_postgresql_schema::{
    current::{CurrentAttributes, E, Entities, EntitySearch},
    name_dictionary::{AttributeNames, EntityTypeNames},
    subscriptions::Subscriptions,
};
use andromeda_postgresql_seaquery::{literal::int_literal, pg_operator::PgBinaryOperator, statement::Statement};
use andromeda_postgresql_stored_values::{dataset_key::DatasetKey, subscription_kind::SubscriptionKindCode, subscription_status::SubscriptionStatusCode};
use sea_query::{Expr, ExprTrait, Iden, JoinType, Keyword, Order, Query, SelectStatement, SimpleExpr, UnionType};
use sqlx::Row;
use strum::IntoEnumIterator;

/// Alias `ca` for the entity's attribute instance rows.
#[derive(Iden, Clone, Copy)]
#[iden = "ca"]
struct Instance;

/// The column naming whether the entity held a Scope.
#[derive(Iden, Clone, Copy)]
#[iden = "scoped"]
struct Scoped;

/// The column answering the watcher probe.
#[derive(Iden, Clone, Copy)]
#[iden = "watched"]
struct Watched;

/// The part of the outline a row belongs to, `part`.
#[derive(Iden, Clone, Copy)]
#[iden = "part"]
struct Part;

/// The part of the outline a row names a type of the entity in.
const TYPE_PART: i32 = 0;

/// The part of the outline a row names an attribute instance of the entity in.
const INSTANCE_PART: i32 = 1;

/// The outline in one statement: one row per type the entity carries, each
/// naming whether it held a Scope and the version a deletion compares against,
/// then one row per attribute instance it holds, the types by name:
///
/// ```sql
/// SELECT n.name, 0 AS part, (s.scope_paths IS NOT NULL) AS scoped, e.entity_key,
///   e.write_count, NULL AS dataset_key, NULL AS attribute_kind
/// FROM entities e JOIN entity_search s ON s.entity_key = e.entity_key
/// JOIN entity_type_names n ON n.entity_type_name_key = ANY(s.entity_type_name_keys)
/// WHERE e.id = $1
/// UNION ALL (SELECT an.name, 1, NULL, NULL, NULL, ca.dataset_key, ca.attribute_kind
///   FROM entities e JOIN current_attributes ca ON ca.entity_key = e.entity_key
///   JOIN attribute_names an ON an.attribute_name_key = ca.attribute_name_key
///   WHERE e.id = $2)
/// ORDER BY part, name
/// ```
///
/// One statement reads the version and the instances from one snapshot, so an
/// instance a concurrent write adds after it moves the version past the one
/// read and the deletion's compare-and-set refuses it, rather than the deletion
/// leaving that instance without a tombstone.
fn outline_statement(target: &ContextTarget, id: &str) -> SelectStatement {
    let mut types = entity_types_statement(target, id);
    types
        .clear_order_by()
        .expr_as(int_literal(TYPE_PART.into()), Part)
        .expr_as(Expr::col((Search, EntitySearch::ScopePaths)).is_not_null(), Scoped)
        .column((E, Entities::EntityKey))
        .column((E, Entities::WriteCount))
        .expr_as(Keyword::Null, CurrentAttributes::DatasetKey)
        .expr_as(Keyword::Null, CurrentAttributes::AttributeKind);
    types
        .union(UnionType::All, outline_instances_statement(target, id))
        .order_by(Part, Order::Asc)
        .order_by(EntityTypeNames::Name, Order::Asc);
    types
}

/// One row per attribute instance the entity holds, its columns aligned with
/// the type rows of [`outline_statement`].
fn outline_instances_statement(target: &ContextTarget, id: &str) -> SelectStatement {
    let mut statement = Query::select();
    statement
        .column((AttributeNameRow, AttributeNames::Name))
        .expr(int_literal(INSTANCE_PART.into()))
        .expr(Keyword::Null)
        .expr(Keyword::Null)
        .expr(Keyword::Null)
        .column((Instance, CurrentAttributes::DatasetKey))
        .column((Instance, CurrentAttributes::AttributeKind))
        .from_as(table_of(target, Entities::Table), E)
        .join_as(
            JoinType::InnerJoin,
            table_of(target, CurrentAttributes::Table),
            Instance,
            Expr::col((Instance, CurrentAttributes::EntityKey)).equals((E, Entities::EntityKey)),
        );
    join_attribute_name(&mut statement, JoinType::InnerJoin, Expr::col((Instance, CurrentAttributes::AttributeNameKey)));
    statement.and_where(Expr::col((E, Entities::Id)).eq(id));
    statement
}

/// The stored codes of every trigger a subscription may list that a deletion
/// raises once clause 5.2.12 expands it: `entityDeleted`, `attributeDeleted`,
/// and `entityUpdated`, which Table 5.2.12-1 defines to include
/// `attributeDeleted`.
///
/// Read off [`effective_notification_triggers`], the expansion matching
/// itself applies, so the probe cannot drift from what a subscription is
/// matched by.
fn deletion_trigger_codes() -> Vec<i16> {
    NotificationTrigger::iter()
        .filter(|&listed| {
            effective_notification_triggers(Some(&[listed]))
                .iter()
                .any(|effective| matches!(effective, NotificationTrigger::EntityDeleted | NotificationTrigger::AttributeDeleted))
        })
        .map(|listed| stored_trigger(listed).code())
        .collect()
}

/// Whether any active, change-driven entity subscription listens for a
/// deletion:
///
/// ```sql
/// SELECT EXISTS (SELECT 1 FROM subscriptions WHERE kind = 1 AND status = 1
///   AND time_interval IS NULL AND notification_triggers && ARRAY[2, 3, 6]) AS watched
/// ```
///
/// A subscription with no explicit trigger selection listens for the clause
/// 5.2.12 default, `attributeCreated` and `attributeUpdated`, which a deletion
/// never raises; a periodic one is notified of current state, never of a
/// change. Types, identifiers and filters are not read: the answer may only be
/// coarser than the matching it guards.
fn deletion_watchers_statement(target: &ContextTarget) -> SelectStatement {
    let watchers = Query::select()
        .expr(Expr::val(1))
        .from(table_of(target, Subscriptions::Table))
        .and_where(Expr::col(Subscriptions::Kind).eq(SubscriptionKindCode::Entity.code()))
        .and_where(Expr::col(Subscriptions::Status).eq(SubscriptionStatusCode::Active.code()))
        .and_where(Expr::col(Subscriptions::TimeInterval).is_null())
        .and_where(SimpleExpr::from(Expr::col(Subscriptions::NotificationTriggers)).array_overlaps(Expr::val(deletion_trigger_codes())))
        .take();
    Query::select().expr_as(Expr::exists(watchers), Watched).take()
}

impl EntityRepository {
    /// The outline of the entity `id` names, or `None` when there is none.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when a read fails or a stored name, family
    /// or `datasetId` does not read back as its domain value.
    pub async fn deletion_outline(&self, target: &ContextTarget, id: &Identifier) -> Result<Option<DeletionOutline>, ContextStoreError> {
        let rows = self.fetch_on(PoolLane::Whole, &outline_statement(target, id.as_str())).await?;
        let part = Part.to_string();
        let parts = rows
            .iter()
            .map(|row| row.try_get::<i32, _>(part.as_str()))
            .collect::<Result<Vec<_>, sqlx::Error>>()?;
        let (type_rows, instance_rows) = rows.split_at(parts.iter().take_while(|&&part| part == TYPE_PART).count());
        let Some(first) = type_rows.first() else {
            return Ok(None);
        };
        let scope = if first.try_get::<bool, _>(Scoped.to_string().as_str())? {
            ScopePresence::Held
        } else {
            ScopePresence::Absent
        };
        let version = EntityVersion::new(
            first.try_get(Entities::EntityKey.to_string().as_str())?,
            first.try_get(Entities::WriteCount.to_string().as_str())?,
        );
        let types = type_rows
            .iter()
            .map(|row| stored_type_name(row.try_get::<&str, _>(0)?))
            .collect::<Result<Vec<_>, ContextStoreError>>()?;
        let instances = instance_rows
            .iter()
            .map(|row| {
                let key = AttributeInstanceKey {
                    attr: stored_attribute_name(row.try_get::<&str, _>(0)?)?,
                    dataset_id: DatasetKey::stored(row.try_get::<&str, _>(CurrentAttributes::DatasetKey.to_string().as_str())?)
                        .dataset_id()
                        .map_err(StoredEntityError::Id)?,
                };
                Ok((
                    key,
                    stored_attribute_family(row.try_get::<i16, _>(CurrentAttributes::AttributeKind.to_string().as_str())?)?,
                ))
            })
            .collect::<Result<Vec<_>, ContextStoreError>>()?;
        Ok(Some(DeletionOutline {
            types,
            instances,
            scope,
            version,
        }))
    }

    /// Whether any subscription a deletion in `target` can notify exists.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the probe fails.
    pub async fn deletion_watchers(&self, target: &ContextTarget) -> Result<DeletionWatchers, ContextStoreError> {
        let statement = &deletion_watchers_statement(target);
        let watched: bool = read_idle(&self.pool, |mut connection| async move {
            statement.to_query_scalar().fetch_one(&mut *connection).await
        })
        .await?;
        Ok(if watched { DeletionWatchers::Possible } else { DeletionWatchers::None })
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::deletion_outline::{deletion_watchers_statement, outline_statement};
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::PostgresQueryBuilder;

    /// The rendered text of the watcher probe, values inlined.
    fn probe(target: &ContextTarget) -> String {
        deletion_watchers_statement(target).to_string(PostgresQueryBuilder)
    }

    #[test]
    fn the_deletion_watcher_probe_renders_the_indexed_exists() {
        let sql = probe(&ContextTarget::Live);
        assert!(sql.starts_with(r#"SELECT EXISTS(SELECT 1 FROM "subscriptions""#), "{sql}");
        for clause in [
            r#""kind" = 1"#,
            r#""status" = 1"#,
            r#""time_interval" IS NULL"#,
            r#""notification_triggers" && ARRAY [2,3,6]"#,
        ] {
            assert!(sql.contains(clause), "{clause}: {sql}");
        }
    }

    /// A default-trigger subscription stores NULL triggers, which overlap
    /// nothing; a periodic one carries a `time_interval`; a paused one another
    /// status. The probe's three conditions exclude each.
    #[test]
    fn default_periodic_and_paused_subscriptions_are_no_deletion_watchers() {
        let sql = probe(&ContextTarget::Live);
        assert!(sql.contains(r#""notification_triggers" &&"#), "{sql}");
        assert!(sql.contains(r#""time_interval" IS NULL"#), "{sql}");
        assert!(sql.contains(r#""status" = 1"#), "{sql}");
    }

    #[test]
    fn the_probe_reads_the_branch_it_is_given() {
        let key = SnapshotKey::try_from(5).expect("a positive snapshot key");
        let target = ContextTarget::Snapshot(SnapshotTarget::published(key, "urn:ngsi-ld:Snapshot:five".parse().expect("a snapshot URI")));
        assert!(probe(&target).contains(r#""snap_5"."subscriptions""#), "{}", probe(&target));
    }

    /// The type rows come first, so the first row read carries the version and
    /// the scope; one statement reads them and the instances from one
    /// snapshot, and no column holds an instance value.
    #[test]
    fn the_outline_reads_types_then_attribute_rows_in_one_statement() {
        assert_statement_snapshot!(
            "deletion-outline-the-outline-reads-types-then-attribute-rows-in-one-statement",
            outline_statement(&ContextTarget::Live, "urn:ngsi-ld:T:1")
        );
    }
}
