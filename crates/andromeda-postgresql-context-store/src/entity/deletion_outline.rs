//! The reads that let a deletion skip assembling the state it removes.
//!
//! The outline is read from the narrowest columns that hold it: the search
//! row names the entity's types and scopes, the identity row its version, and
//! each `current_attributes` row the name, `datasetId` and family of one
//! attribute instance, without its value or sub-attributes. One statement
//! outlines one entity or a whole batch chunk alike. The watcher probe asks
//! the branch's subscription relation, which every replica sharing the
//! database reads alike.

use crate::{
    entity::{
        dictionary_join::{AttributeNameRow, join_attribute_name},
        entity_types::{Search, types_statement},
        mapper::{stored_attribute_family, stored_attribute_name, stored_type_name, stored_uri},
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
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, scope::presence::ScopePresence};
use andromeda_ngsi_ld_model::notification::{NotificationTrigger, effective_notification_triggers};
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_pool::{idle_checkout::read_idle, pool_share::PoolLane};
use andromeda_postgresql_schema::{
    current::{CurrentAttributes, E, Entities, EntitySearch},
    name_dictionary::AttributeNames,
    subscriptions::Subscriptions,
};
use andromeda_postgresql_seaquery::{
    literal::int_literal,
    pg_array::among_selected,
    pg_operator::PgBinaryOperator,
    statement::Statement,
    statement_arguments::StatementArguments,
    statement_shapes::{ShapedStatement, StatementShapes},
    supplied_membership::{SuppliedMembership, is_member_of},
};
use andromeda_postgresql_stored_values::{dataset_key::DatasetKey, subscription_kind::SubscriptionKindCode, subscription_status::SubscriptionStatusCode};
use sea_query::{Expr, ExprTrait, Iden, JoinType, Keyword, Query, SelectStatement, SimpleExpr, UnionType};
use sqlx::{Row, postgres::PgRow};
use std::collections::{HashMap, hash_map::Entry};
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

/// The shape of an outline read: the branch it reads and how many entities it
/// names.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct OutlineShape {
    /// The branch read.
    target: ContextTarget,
    /// The identifiers of the entities outlined.
    ids: SuppliedMembership,
}

/// The text of the outline read, by shape.
static OUTLINE_READS: StatementShapes<OutlineShape> = StatementShapes::new();

/// The outline read of the entities `ids` names in the branch `target` names,
/// the identifiers supplied once for both of its parts.
fn outline_read<'a>(target: &ContextTarget, ids: &'a [Identifier]) -> ShapedStatement<'a> {
    let mut arguments = StatementArguments::default();
    let shape = OutlineShape {
        target: target.clone(),
        ids: arguments.membership(ids.iter().map(Identifier::as_str).collect::<Vec<&str>>()),
    };
    OUTLINE_READS.shaped(&shape, arguments, outline_statement)
}

/// The outlines in one statement: one row per type each entity carries, each
/// naming the entity, whether it held a Scope and the version a deletion
/// compares against, then one row per attribute instance each holds, keyed by
/// its entity's key, the types and names by name:
///
/// ```sql
/// SELECT n.name, 0 AS part, e.id, (s.scope_paths IS NOT NULL) AS scoped,
///   e.entity_key, e.write_count, NULL AS dataset_key, NULL AS attribute_kind
/// FROM entities e JOIN entity_search s ON s.entity_key = e.entity_key
/// JOIN entity_type_names n ON n.entity_type_name_key = ANY(s.entity_type_name_keys)
/// WHERE s.entity_key = ANY(ARRAY(SELECT entity_key FROM entities
///   WHERE id = $1 | id = ANY($1)))
/// UNION ALL (SELECT an.name, 1, NULL, NULL, ca.entity_key, NULL, ca.dataset_key,
///   ca.attribute_kind
///   FROM current_attributes ca
///   JOIN attribute_names an ON an.attribute_name_key = ca.attribute_name_key
///   WHERE ca.entity_key = ANY(ARRAY(SELECT entity_key FROM entities
///     WHERE id = $1 | id = ANY($1))))
/// ```
///
/// One statement reads the version and the instances from one snapshot, so an
/// instance a concurrent write adds after it moves the version past the one
/// read and the deletion's compare-and-set refuses it, rather than the deletion
/// leaving that instance without a tombstone. Each part reaches the search and
/// attribute rows through an index condition on the entities' keys, collected
/// once, so statistics that count none of those rows never turn the read into
/// a scan of the whole table. Nothing is sorted: the rows are grouped by entity
/// once read, and the types of each listed by name.
fn outline_statement(shape: &OutlineShape) -> SelectStatement {
    let outlined = |operand: Expr| among_selected(operand, outlined_keys(&shape.target, shape.ids));
    let mut types = types_statement(&shape.target, outlined(Expr::col((Search, EntitySearch::EntityKey))));
    types
        .expr_as(int_literal(TYPE_PART.into()), Part)
        .column((E, Entities::Id))
        .expr_as(Expr::col((Search, EntitySearch::ScopePaths)).is_not_null(), Scoped)
        .column((E, Entities::EntityKey))
        .column((E, Entities::WriteCount))
        .expr_as(Keyword::Null, CurrentAttributes::DatasetKey)
        .expr_as(Keyword::Null, CurrentAttributes::AttributeKind);
    types.union(
        UnionType::All,
        outline_instances_statement(&shape.target, outlined(Expr::col((Instance, CurrentAttributes::EntityKey)))),
    );
    types
}

/// The keys of the entities `ids` names in the branch `target` names.
fn outlined_keys(target: &ContextTarget, ids: SuppliedMembership) -> SelectStatement {
    Query::select()
        .column(Entities::EntityKey)
        .from(table_of(target, Entities::Table))
        .and_where(is_member_of(Expr::col(Entities::Id), ids))
        .take()
}

/// One row per attribute instance `outlined` selects, its columns aligned with
/// the type rows of [`outline_statement`].
fn outline_instances_statement(target: &ContextTarget, outlined: SimpleExpr) -> SelectStatement {
    let mut statement = Query::select();
    statement
        .column((AttributeNameRow, AttributeNames::Name))
        .expr(int_literal(INSTANCE_PART.into()))
        .expr(Keyword::Null)
        .expr(Keyword::Null)
        .column((Instance, CurrentAttributes::EntityKey))
        .expr(Keyword::Null)
        .column((Instance, CurrentAttributes::DatasetKey))
        .column((Instance, CurrentAttributes::AttributeKind))
        .from_as(table_of(target, CurrentAttributes::Table), Instance);
    join_attribute_name(&mut statement, JoinType::InnerJoin, Expr::col((Instance, CurrentAttributes::AttributeNameKey)));
    statement.and_where(outlined);
    statement
}

/// The names of the outline's columns, rendered once for every row read.
struct OutlineColumns {
    /// The part a row belongs to.
    part: String,
    /// The entity's identifier, on a type row.
    id: String,
    /// Whether the entity held a Scope, on a type row.
    scoped: String,
    /// The entity's key.
    entity_key: String,
    /// The entity's write count, on a type row.
    write_count: String,
    /// The instance's `datasetId` key, on an instance row.
    dataset_key: String,
    /// The instance's family, on an instance row.
    attribute_kind: String,
}

impl OutlineColumns {
    /// The names [`outline_statement`] selects.
    fn new() -> OutlineColumns {
        OutlineColumns {
            part: Part.to_string(),
            id: Entities::Id.to_string(),
            scoped: Scoped.to_string(),
            entity_key: Entities::EntityKey.to_string(),
            write_count: Entities::WriteCount.to_string(),
            dataset_key: CurrentAttributes::DatasetKey.to_string(),
            attribute_kind: CurrentAttributes::AttributeKind.to_string(),
        }
    }
}

/// The outlines of the entities whose type rows `rows` holds, keyed by the
/// entity's key, each holding its types and nothing else yet.
fn outlined_heads(rows: &[&PgRow], columns: &OutlineColumns) -> Result<HashMap<i64, (Identifier, DeletionOutline)>, ContextStoreError> {
    let mut heads: HashMap<i64, (Identifier, DeletionOutline)> = HashMap::new();
    for row in rows {
        let key: i64 = row.try_get(columns.entity_key.as_str())?;
        let type_name = stored_type_name(row.try_get::<&str, _>(0)?)?;
        match heads.entry(key) {
            Entry::Occupied(mut head) => head.get_mut().1.types.push(type_name),
            Entry::Vacant(head) => {
                let scope = if row.try_get::<bool, _>(columns.scoped.as_str())? {
                    ScopePresence::Held
                } else {
                    ScopePresence::Absent
                };
                let outline = DeletionOutline {
                    types: vec![type_name],
                    instances: Vec::new(),
                    scope,
                    version: EntityVersion::new(key, row.try_get(columns.write_count.as_str())?),
                };
                head.insert((stored_uri(row.try_get::<&str, _>(columns.id.as_str())?)?, outline));
            }
        }
    }
    Ok(heads)
}

/// The attribute name `raw` spells, parsed once however many instances of a
/// read carry it.
fn attribute_name<'r>(parsed: &mut HashMap<&'r str, AttributeName>, raw: &'r str) -> Result<AttributeName, ContextStoreError> {
    if let Some(name) = parsed.get(raw) {
        return Ok(name.clone()); // clone: each instance owns its name
    }
    let name = stored_attribute_name(raw)?;
    parsed.insert(raw, name.clone()); // clone: the read keeps the name for the instances that follow
    Ok(name)
}

/// The outlines `rows` holds, keyed by identifier: an entity without a type
/// row is no entity, whatever instance rows name its key.
fn outlines_of(rows: &[PgRow]) -> Result<HashMap<Identifier, DeletionOutline>, ContextStoreError> {
    let columns = OutlineColumns::new();
    let mut type_rows = Vec::new();
    let mut instance_rows = Vec::new();
    for row in rows {
        if row.try_get::<i32, _>(columns.part.as_str())? == TYPE_PART {
            type_rows.push(row);
        } else {
            instance_rows.push(row);
        }
    }
    let mut heads = outlined_heads(&type_rows, &columns)?;
    let mut names = HashMap::new();
    for row in instance_rows {
        let Some((_, outline)) = heads.get_mut(&row.try_get::<i64, _>(columns.entity_key.as_str())?) else {
            continue;
        };
        let key = AttributeInstanceKey {
            attr: attribute_name(&mut names, row.try_get::<&str, _>(0)?)?,
            dataset_id: DatasetKey::stored(row.try_get::<&str, _>(columns.dataset_key.as_str())?)
                .dataset_id()
                .map_err(StoredEntityError::Id)?,
        };
        let family = stored_attribute_family(row.try_get::<i16, _>(columns.attribute_kind.as_str())?)?;
        outline.instances.push((key, family));
    }
    Ok(heads
        .into_values()
        .map(|(id, mut outline)| {
            // Clause 4.6.3 gives the types no order; they are listed by name
            // so every outline of one entity lists them alike.
            outline.types.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
            (id, outline)
        })
        .collect())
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
    /// The outline of every entity `ids` names, keyed by identifier, in one
    /// statement: an identifier that names no entity has no entry.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the read fails or a stored
    /// identifier, name, family or `datasetId` does not read back as its
    /// domain value.
    pub async fn deletion_outlines(&self, target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, DeletionOutline>, ContextStoreError> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = self.fetch_shaped_on(PoolLane::Whole, || outline_read(target, ids)).await?;
        outlines_of(&rows)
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
    use crate::entity::deletion_outline::{deletion_watchers_statement, outline_read};
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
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

    /// The identifiers `ids` names, parsed.
    fn identifiers(ids: &[&str]) -> Vec<Identifier> {
        ids.iter().map(|id| id.parse().expect("an entity identifier")).collect()
    }

    /// Each type row carries its entity's identifier, version and scope, and
    /// each instance row its entity's key; one statement reads them from one
    /// snapshot, no column holds an instance value, and nothing is sorted.
    #[test]
    fn one_entity_is_outlined_through_its_identifier_bound_alone() {
        let ids = identifiers(&["urn:ngsi-ld:T:1"]);
        assert_statement_snapshot!(
            "deletion-outline-one-entity-is-outlined-through-its-identifier-bound-alone",
            outline_read(&ContextTarget::Live, &ids)
        );
    }

    /// A batch chunk binds its identifiers as one array, which both parts of
    /// the statement read.
    #[test]
    fn a_chunk_is_outlined_through_one_array_of_identifiers() {
        let ids = identifiers(&["urn:ngsi-ld:T:1", "urn:ngsi-ld:T:2"]);
        assert_statement_snapshot!(
            "deletion-outline-a-chunk-is-outlined-through-one-array-of-identifiers",
            outline_read(&ContextTarget::Live, &ids)
        );
    }
}
