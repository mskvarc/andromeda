//! Releasing the claims of instances that left the history.
//!
//! A write that supplies an `instanceId` (clause 4.5.7) stakes a claim on it,
//! `(entity, attribute, instanceId)`, so that no two writes at once give one
//! attribute two instances of that identifier, in two datasets, which no key of
//! the history refuses. A claim has no use once the history holds no such
//! instance. Left behind it makes no answer wrong, because a write releases the
//! claim of an instance before it stakes its own, but the table then holds every
//! identifier a client ever chose. What removes instances therefore releases
//! their claims: the deletion of a whole attribute by the attribute, the deletion
//! of some of its instances by the rows it is about to remove, and retention,
//! which drops whole chunks and never sees a row, by the rows the history still
//! holds.
//!
//! The claims and the rows are compared in one pass over both, grouped by the
//! instance they name. A join of the two would compare each claim with each row
//! wherever the planner counts too few of either, and one Entity can hold any
//! number of them. The claims a pass finds are named by where they lie, so none
//! is looked up again.
//!
//! A deletion holds the lock of its Entity, under which every writer of the
//! Entity stakes and releases claims. Retention takes no such lock: reading what
//! an Entity still holds takes as long as its history is, and its writes would
//! wait for all of it. One statement finds and deletes its claims. A claim and the row it
//! stands for commit together, so in the one snapshot a claim without a row has
//! lost it, and a claim staked anew since is another row of the table. A claim a
//! write is releasing at that moment is passed over, so retention never waits
//! for a write, while a write that names one of the instances again waits for the
//! batch to commit.

use crate::{error::TemporalStoreError, repo::TemporalRepository, statement_timeout_allowance::allow_unbounded_statements};
use andromeda_ngsi_ld_lexicon::instance_identity::RenderedInstanceId;
use andromeda_postgresql_schema::temporal::{AttributeHistory, AttributeHistoryInstanceClaims, TemporalAttributeStreams};
use andromeda_postgresql_seaquery::{
    aggregate::count_all,
    branch::qualified,
    cast::{cast, typed_null},
    literal::{int_literal, text_literal},
    pg_array::{among_selected, is_any_of},
    pg_operator::PgBinaryOperator,
    pg_type::PostgresType,
    statement::Statement,
};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_key::EntityKey};
use andromeda_postgresql_temporal_query::alias::{Ah, S};
use sea_query::{
    Condition,
    DeleteStatement,
    DynIden,
    Expr,
    ExprTrait,
    Func,
    Iden,
    JoinType,
    LockBehavior,
    LockType,
    Order,
    Query,
    SelectStatement,
    SimpleExpr,
    UnionType,
};
use sqlx::PgConnection;

/// How many Temporal Evolutions one pass of retention compares with their
/// claims: enough to amortise the round trips, few enough that the instances
/// read for one pass stay a small part of the history.
const RETENTION_RELEASE_BATCH: u64 = 500;

/// Alias `ic`: a claim.
#[derive(Iden, Clone, Copy)]
#[iden = "ic"]
struct Claim;

/// The claims and the history rows of some streams under one shape, `named`.
#[derive(Iden, Clone, Copy)]
#[iden = "named"]
struct Named;

/// The columns of [`Named`].
#[derive(Iden, Clone, Copy)]
enum NamedColumn {
    /// The Entity of the instance.
    #[iden = "entity_key"]
    Entity,
    /// The attribute of the instance.
    #[iden = "attribute_name_key"]
    Attribute,
    /// The `instanceId` as text, whichever column a history row holds it in.
    #[iden = "instance_id"]
    Instance,
    /// Where the claim lies; NULL for a history row.
    #[iden = "claim"]
    Claim,
}

/// The place of a row in its table, `ctid`, which names it to the statement
/// that read it.
#[derive(Iden, Clone, Copy)]
#[iden = "ctid"]
struct Place;

/// Release the claims of the instances the rows of `stream_keys` that `removed`
/// selects hold, before those rows are removed.
///
/// Most attributes hold no instance a client named. Their streams are told
/// apart by one probe of the claims each, and none of their history is read.
/// The caller holds the lock of the Entities.
///
/// # Errors
///
/// Returns [`TemporalStoreError::Database`] when a statement fails.
pub(crate) async fn release_removed_claims(
    connection: &mut PgConnection,
    schema: Option<&DynIden>,
    stream_keys: &[i64],
    removed: impl FnOnce(&[i64]) -> Condition,
) -> Result<(), TemporalStoreError> {
    if stream_keys.is_empty() {
        return Ok(());
    }
    let within = is_any_of(Expr::col((S, TemporalAttributeStreams::StreamKey)), stream_keys.iter().copied());
    let claimed: Vec<i64> = claimed_streams(schema, within).to_query_scalar().fetch_all(&mut *connection).await?;
    if claimed.is_empty() {
        return Ok(());
    }
    removed_claims_statement(schema, &claimed, removed(&claimed))
        .to_query()
        .execute(connection)
        .await?;
    Ok(())
}

/// Release every claim on an instance of one attribute of an Entity, whose
/// history goes whole. The caller holds the lock of the Entity.
///
/// # Errors
///
/// Returns [`TemporalStoreError::Database`] when the statement fails.
pub(crate) async fn release_attribute_claims(
    connection: &mut PgConnection,
    schema: Option<&DynIden>,
    entity_key: EntityKey,
    attribute: AttributeNameKey,
) -> Result<(), TemporalStoreError> {
    attribute_claims_statement(schema, entity_key, attribute).to_query().execute(connection).await?;
    Ok(())
}

impl TemporalRepository {
    /// Release every claim of the live branch on an instance its history no
    /// longer holds, a batch of Entities per transaction, returning how many
    /// went.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError::Database`] when a statement fails.
    pub(crate) async fn release_departed_claims(&self) -> Result<u64, TemporalStoreError> {
        let mut released = 0;
        let mut after = 0_i64;
        loop {
            let mut transaction = self.pool.begin().await?;
            allow_unbounded_statements(&mut transaction).await?;
            let entities: Vec<i64> = claiming_entities_statement(after).to_query_scalar().fetch_all(&mut *transaction).await?;
            let Some(last) = entities.last().copied() else {
                transaction.commit().await?;
                return Ok(released);
            };
            released += departed_claims_statement(&entities)
                .to_query()
                .execute(&mut *transaction)
                .await?
                .rows_affected();
            transaction.commit().await?;
            after = last;
        }
    }
}

/// The streams `within` selects under `s` whose attribute holds a claim.
fn claimed_streams(schema: Option<&DynIden>, within: SimpleExpr) -> SelectStatement {
    let claim = Query::select()
        .expr(int_literal(1))
        .from(qualified(schema, AttributeHistoryInstanceClaims::Table).alias(Claim))
        .and_where(Expr::col((Claim, AttributeHistoryInstanceClaims::EntityKey)).equals((S, TemporalAttributeStreams::EntityKey)))
        .and_where(Expr::col((Claim, AttributeHistoryInstanceClaims::AttributeNameKey)).equals((S, TemporalAttributeStreams::AttributeNameKey)))
        .to_owned();
    Query::select()
        .column((S, TemporalAttributeStreams::StreamKey))
        .from(qualified(schema, TemporalAttributeStreams::Table).alias(S))
        .and_where(within)
        .and_where(Expr::exists(claim))
        .to_owned()
}

/// The next batch of Entities after the key `after` that hold a claim.
fn claiming_entities_statement(after: i64) -> SelectStatement {
    Query::select()
        .distinct()
        .column(AttributeHistoryInstanceClaims::EntityKey)
        .from(AttributeHistoryInstanceClaims::Table)
        .and_where(Expr::col(AttributeHistoryInstanceClaims::EntityKey).gt(after))
        .order_by(AttributeHistoryInstanceClaims::EntityKey, Order::Asc)
        .limit(RETENTION_RELEASE_BATCH)
        .to_owned()
}

/// Delete the claims of one attribute.
fn attribute_claims_statement(schema: Option<&DynIden>, entity_key: EntityKey, attribute: AttributeNameKey) -> DeleteStatement {
    Query::delete()
        .from_table(qualified(schema, AttributeHistoryInstanceClaims::Table))
        .and_where(Expr::col(AttributeHistoryInstanceClaims::EntityKey).eq(entity_key.get()))
        .and_where(Expr::col(AttributeHistoryInstanceClaims::AttributeNameKey).eq(attribute.get()))
        .to_owned()
}

/// Delete the claims on the instances of the rows `removed` selects under `ah`,
/// all of them in one of `stream_keys`.
fn removed_claims_statement(schema: Option<&DynIden>, stream_keys: &[i64], removed: Condition) -> DeleteStatement {
    let owners = Query::select()
        .column(TemporalAttributeStreams::EntityKey)
        .from(qualified(schema, TemporalAttributeStreams::Table))
        .and_where(is_any_of(Expr::col(TemporalAttributeStreams::StreamKey), stream_keys.iter().copied()))
        .to_owned();
    let owned = among_selected(Expr::col((Claim, AttributeHistoryInstanceClaims::EntityKey)), owners);
    let mut claims = claims_beside_rows(schema, owned, removed);
    claims.and_having(claims_named().gt(int_literal(0))).and_having(count_all().gt(claims_named()));
    delete_at(schema, claims)
}

/// Delete the claims of the Entities `entities` names that no history row of
/// theirs stands for, but those another transaction holds.
fn departed_claims_statement(entities: &[i64]) -> DeleteStatement {
    let of_entities = |column: SimpleExpr| is_any_of(column, entities.iter().copied());
    let held = among_selected(
        Expr::col((Ah, AttributeHistory::StreamKey)),
        claimed_streams(None, of_entities(Expr::col((S, TemporalAttributeStreams::EntityKey)))),
    );
    let mut departed = claims_beside_rows(
        None,
        of_entities(Expr::col((Claim, AttributeHistoryInstanceClaims::EntityKey))),
        Condition::all().add(held),
    );
    departed.and_having(count_all().eq(claims_named()));
    let unlocked = Query::select()
        .column(Place)
        .from(AttributeHistoryInstanceClaims::Table)
        .and_where(among_selected(Expr::col(Place), departed))
        .lock_with_behavior(LockType::Update, LockBehavior::SkipLocked)
        .to_owned();
    delete_at(None, unlocked)
}

/// Delete the claims at the places `places` selects.
fn delete_at(schema: Option<&DynIden>, places: SelectStatement) -> DeleteStatement {
    Query::delete()
        .from_table(qualified(schema, AttributeHistoryInstanceClaims::Table))
        .and_where(among_selected(Expr::col(Place), places))
        .to_owned()
}

/// How many claims are among the group.
fn claims_named() -> SimpleExpr {
    Func::count(Expr::col((Named, NamedColumn::Claim))).into()
}

/// The place of the claim on each instance that a claim `claims` selects under
/// `ic` or a history row `rows` selects under `ah` names, one row for each
/// instance; NULL for an instance no claim names.
fn claims_beside_rows(schema: Option<&DynIden>, claims: SimpleExpr, rows: Condition) -> SelectStatement {
    let claim = |column: AttributeHistoryInstanceClaims| Expr::col((Claim, column));
    let stream = |column: TemporalAttributeStreams| Expr::col((S, column));
    let mut named = Query::select();
    named
        .expr_as(claim(AttributeHistoryInstanceClaims::EntityKey), NamedColumn::Entity)
        .expr_as(claim(AttributeHistoryInstanceClaims::AttributeNameKey), NamedColumn::Attribute)
        .expr_as(claim(AttributeHistoryInstanceClaims::VerbatimInstanceId), NamedColumn::Instance)
        .expr_as(Expr::col((Claim, Place)), NamedColumn::Claim)
        .from(qualified(schema, AttributeHistoryInstanceClaims::Table).alias(Claim))
        .and_where(claims);
    let held = Query::select()
        .expr(stream(TemporalAttributeStreams::EntityKey))
        .expr(stream(TemporalAttributeStreams::AttributeNameKey))
        .expr(instance_id_text())
        .expr(typed_null(PostgresType::Tid))
        .from(qualified(schema, AttributeHistory::Table).alias(Ah))
        .join_as(
            JoinType::Join,
            qualified(schema, TemporalAttributeStreams::Table),
            S,
            stream(TemporalAttributeStreams::StreamKey).equals((Ah, AttributeHistory::StreamKey)),
        )
        .cond_where(rows)
        .to_owned();
    named.union(UnionType::All, held);
    Query::select()
        .expr(Func::max(Expr::col((Named, NamedColumn::Claim))))
        .from_subquery(named, Named)
        .group_by_columns([NamedColumn::Entity, NamedColumn::Attribute, NamedColumn::Instance].map(|column| (Named, column)))
        .to_owned()
}

/// The `instanceId` of the history row under `ah` as the text a claim holds it
/// in: the one its write supplied, or the one its UUID stands for.
fn instance_id_text() -> SimpleExpr {
    let generated = cast(Expr::col((Ah, AttributeHistory::GeneratedInstanceId)), PostgresType::Text);
    Func::coalesce([
        Expr::col((Ah, AttributeHistory::VerbatimInstanceId)),
        text_literal(&RenderedInstanceId::generated_prefix()).concat_text(generated),
    ])
    .into()
}

#[cfg(test)]
mod tests {
    use crate::claim_release::{attribute_claims_statement, claimed_streams, claiming_entities_statement, departed_claims_statement, removed_claims_statement};
    use andromeda_postgresql_schema::temporal::{AttributeHistory, TemporalAttributeStreams};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, pg_array::is_any_of};
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_key::EntityKey};
    use andromeda_postgresql_temporal_query::alias::{Ah, S};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Condition, DynIden, Expr, IntoIden, PostgresQueryBuilder};

    /// The rows of the streams 4 and 5.
    fn rows() -> Condition {
        Condition::all().add(is_any_of(Expr::col((Ah, AttributeHistory::StreamKey)), [4, 5]))
    }

    /// A claim holds the identifier as text in either form, so a row is read as
    /// the text its identifier has, and a claim goes with the row it stands for.
    #[test]
    fn a_deletion_releases_the_claims_the_rows_it_removes_stand_for() {
        assert_statement_snapshot!(
            "claim-release-a-deletion-releases-the-claims-the-rows-it-removes-stand-for",
            removed_claims_statement(None, &[4, 5], rows())
        );
    }

    /// Retention sees no row it drops, so a claim goes when the history holds
    /// no row for it. One statement reads both, and it waits for no claim
    /// another transaction holds.
    #[test]
    fn retention_releases_the_claims_no_row_stands_for_and_waits_for_none() {
        assert_statement_snapshot!(
            "claim-release-retention-releases-the-claims-no-row-stands-for-and-waits-for-none",
            departed_claims_statement(&[7, 8])
        );
    }

    /// An attribute without a claim has none of its history read.
    #[test]
    fn only_a_stream_whose_attribute_holds_a_claim_is_read() {
        let within = is_any_of(Expr::col((S, TemporalAttributeStreams::StreamKey)), [4, 5]);
        assert_eq!(
            claimed_streams(None, within).to_string(PostgresQueryBuilder),
            concat!(
                r#"SELECT "s"."stream_key" FROM "temporal_attribute_streams" AS "s" WHERE "s"."stream_key" = ANY(ARRAY [4,5]) AND "#,
                r#"EXISTS(SELECT 1 FROM "attribute_history_instance_claims" AS "ic" "#,
                r#"WHERE "ic"."entity_key" = "s"."entity_key" AND "ic"."attribute_name_key" = "s"."attribute_name_key")"#
            )
        );
    }

    #[test]
    fn retention_walks_the_entities_that_hold_a_claim_in_key_order() {
        assert_eq!(
            claiming_entities_statement(41).to_string(PostgresQueryBuilder),
            r#"SELECT DISTINCT "entity_key" FROM "attribute_history_instance_claims" WHERE "entity_key" > 41 ORDER BY "entity_key" ASC LIMIT 500"#
        );
    }

    #[test]
    fn a_whole_attribute_releases_its_claims_by_their_key() {
        let key = EntityKey::try_from(7).expect("a positive key");
        assert_eq!(
            attribute_claims_statement(None, key, AttributeNameKey::from(3)).to_string(PostgresQueryBuilder),
            r#"DELETE FROM "attribute_history_instance_claims" WHERE "entity_key" = 7 AND "attribute_name_key" = 3"#
        );
    }

    #[test]
    fn a_snapshot_branch_releases_the_claims_of_its_own_relations() {
        let schema: DynIden = Alias::new("snap_7").into_iden();
        let sql = removed_claims_statement(Some(&schema), &[4], rows()).to_string(PostgresQueryBuilder);
        for relation in ["attribute_history", "attribute_history_instance_claims", "temporal_attribute_streams"] {
            assert!(
                sql.contains(&format!(r#""snap_7"."{relation}""#)) && !sql.contains(&format!(r#"FROM "{relation}""#)),
                "{sql}"
            );
        }
    }
}
