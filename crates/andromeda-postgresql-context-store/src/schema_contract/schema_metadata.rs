//! The `schema_metadata` singleton: stamping it, reading it, and verifying it.

use crate::{
    migration_set::tenant::TENANT_LEDGER,
    schema_contract::{
        contract::SchemaContract,
        error::SchemaContractError,
        migrations_digest::MigrationsDigest,
        schema_version::SchemaVersion,
        server_requirements::verify_server_requirements,
    },
};
use andromeda_postgresql_schema::tenancy::SchemaMetadata;
use andromeda_postgresql_seaquery::{scalar_subquery::scalar_subquery, statement::Statement};
use sea_query::{
    Alias,
    Expr,
    ExprTrait,
    InsertStatement,
    OnConflict,
    Order,
    Query,
    SelectStatement,
    SimpleExpr,
    UpdateStatement,
    error::Error as SeaQueryError,
};
use sqlx::{Executor, PgConnection, PgPool, Postgres, Row};

/// Refuse a tenant whose schema is not the one this binary was built against,
/// stamping a database that has never carried a stamp and re-stamping one
/// this call itself confirms was legitimately upgraded to it.
///
/// The stamp is read first, before anything is written, because a stamp that
/// is already present is evidence about a database this process did not just
/// create: overwriting it on sight would turn real drift (a fleet running
/// two binaries, a tenant restored from an older backup, manual surgery)
/// into a silently repaired row instead of a refusal. Three cases follow from
/// that reading:
///
/// * No stamp at all: this is the one moment the migrated schema and the
///   binary's contract are known to agree, so this is the only other path
///   that writes one.
/// * A stamp at or ahead of the contract: compared as-is by
///   [`refuse_on_mismatch`], since the caller's migrator has already brought
///   the schema forward and a stamp this call did not just write can only
///   agree or be ahead of what it should be.
/// * A stamp behind the contract: [`reconcile_upgrade`] decides whether the
///   tenant was demonstrably carried forward by an earlier binary, in which
///   case the stamp is advanced, or the stamp is drift the migrator's own
///   checksum check could not see, in which case it is refused exactly like
///   any other mismatch.
///
/// Reading the stamp back after every write turns a database whose
/// `schema_metadata` row cannot be written or does not survive into a refusal
/// here rather than into a failure on the first query that depends on the new
/// shape.
///
/// # Errors
///
/// Returns [`SchemaContractError`] when the server or its extensions are below
/// the floor the schema depends on, when the stamp cannot be read or written,
/// when a freshly written stamp does not read back, or when the stamp the
/// tenant carries names a different schema version or migration set than this
/// binary requires.
pub async fn ensure_schema_contract(pool: &PgPool, contract: &SchemaContract) -> Result<(), SchemaContractError> {
    verify_server_requirements(pool).await?;

    let Some(stamped) = read_stamp(pool).await? else {
        stamp(pool, contract).await?;
        let restamped = read_stamp(pool).await?.ok_or(SchemaContractError::Unstamped {
            expected_version: contract.version(),
            expected_digest: contract.digest(),
        })?;
        return refuse_on_mismatch(&restamped, contract);
    };
    if stamped.version < contract.version() {
        return reconcile_upgrade(pool, &stamped, contract).await;
    }
    refuse_on_mismatch(&stamped, contract)
}

/// Advance a stamp that is behind the contract, once the tenant's own applied
/// migration history proves it is a completed upgrade rather than drift.
///
/// By the time this runs, [`migrate_tenant_db`] has already applied every
/// migration the binary embeds, so the tenant's schema itself is at
/// `contract`'s version; what is still unproven is whether the *stamp* left
/// behind by an earlier binary is trustworthy. It is trustworthy exactly when
/// the migrations actually recorded as applied, up to and including the
/// stamped version, digest to the value the stamp claims. That is proof that the
/// earlier binary's stamp described this tenant's real history rather than
/// one inherited from an unrelated migration path that happens to name the
/// same version.
///
/// The tenant ledger is queried rather than recomputed from the embedded
/// migrator's own list: a migration file the current binary no longer embeds
/// would be invisible to a binary-only recomputation, which would silently
/// turn a diverged history into an accepted upgrade.
///
/// The query is bounded only above, by the stamped version. The ledger holds
/// the tenant set's history and nothing else (the platform set the default
/// tenant's database also carries is recorded in a ledger of its own), so
/// every row up to the stamp is part of the history the stamp describes.
///
/// [`migrate_tenant_db`]: crate::tenant_migration::migrate_tenant_db
async fn reconcile_upgrade(pool: &PgPool, stamped: &StampedContract, contract: &SchemaContract) -> Result<(), SchemaContractError> {
    let applied_digest = applied_migrations_digest_up_to(pool, stamped.version).await?;
    if applied_digest != stamped.digest {
        return Err(SchemaContractError::MigrationsDigestMismatch {
            expected: applied_digest,
            found: stamped.digest,
        });
    }
    restamp(pool, contract).await?;
    let restamped = read_stamp(pool).await?.ok_or(SchemaContractError::Unstamped {
        expected_version: contract.version(),
        expected_digest: contract.digest(),
    })?;
    refuse_on_mismatch(&restamped, contract)
}

/// The digest of a tenant's actually-applied migrations up to and including
/// `up_to_version`, as the tenant ledger itself records them.
async fn applied_migrations_digest_up_to(pool: &PgPool, up_to_version: SchemaVersion) -> Result<MigrationsDigest, SchemaContractError> {
    let rows = applied_migrations_digest_statement(i64::from(up_to_version.get()))
        .to_query()
        .fetch_all(pool)
        .await?;
    let records = rows
        .iter()
        .map(|row| -> Result<(i64, String, Vec<u8>), sqlx::Error> { Ok((row.try_get("version")?, row.try_get("description")?, row.try_get("checksum")?)) })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MigrationsDigest::of_records(
        records
            .iter()
            .map(|(version, description, checksum)| (*version, description.as_str(), checksum.as_slice())),
    ))
}

/// Refuse a tenant whose schema is not the one this binary was built against.
///
/// Unlike [`ensure_schema_contract`], this never writes: an absent stamp is
/// refused rather than filled in.
///
/// # Errors
///
/// Returns [`SchemaContractError`] when the server or its extensions are below
/// the floor the schema depends on, when the stamp cannot be read,
/// [`SchemaContractError::Unstamped`] when the tenant carries no stamp at all,
/// and a version or digest mismatch when the stamp names a different schema
/// version or migration set than this binary requires.
pub async fn verify_schema_contract(connection: &mut PgConnection, contract: &SchemaContract) -> Result<(), SchemaContractError> {
    verify_server_requirements(&mut *connection).await?;

    let Some(stamped) = read_stamp(&mut *connection).await? else {
        return Err(SchemaContractError::Unstamped {
            expected_version: contract.version(),
            expected_digest: contract.digest(),
        });
    };
    refuse_on_mismatch(&stamped, contract)
}

/// Compare a stamp actually read from a tenant against what this binary
/// requires, refusing on the first mismatch.
fn refuse_on_mismatch(stamped: &StampedContract, contract: &SchemaContract) -> Result<(), SchemaContractError> {
    if stamped.version != contract.version() {
        return Err(SchemaContractError::SchemaVersionMismatch {
            expected: contract.version(),
            found: stamped.version,
        });
    }
    if stamped.digest != contract.digest() {
        return Err(SchemaContractError::MigrationsDigestMismatch {
            expected: contract.digest(),
            found: stamped.digest,
        });
    }
    Ok(())
}

/// Write the singleton, if nothing has claimed it yet.
///
/// `DO NOTHING` rather than `DO UPDATE` on purpose: the caller has already
/// established the row was absent, but nothing stops a concurrent tenant boot
/// from winning the race between that read and this write. Losing the race
/// leaves the other writer's stamp in place, which the caller's read-back then
/// verifies like any other pre-existing stamp, and a race resolves to a refusal
/// on mismatch, never to two stamps clobbering each other.
async fn stamp(pool: &PgPool, contract: &SchemaContract) -> Result<(), SchemaContractError> {
    let statement = stamp_statement(contract.version().get(), contract.digest().to_string())
        .map_err(|error| SchemaContractError::Database(sqlx::Error::Protocol(error.to_string())))?;
    statement.to_query().execute(pool).await?;
    Ok(())
}

/// Advance an existing stamp to the contract the migrator just brought the
/// database up to.
///
/// Unlike [`stamp`], this always writes: the caller has already confirmed the
/// existing stamp's digest matches the tenant's true applied history, so this
/// is not a race between two first-boot writers deciding who claims an absent
/// row. Two concurrent upgraders reconciling the same tenant both compute the
/// same target version and digest from their own (identical) binary, so a
/// lost race here converges on the same values rather than clobbering a
/// competing write with a different one.
async fn restamp(pool: &PgPool, contract: &SchemaContract) -> Result<(), SchemaContractError> {
    restamp_statement(contract.version().get(), contract.digest().to_string())
        .to_query()
        .execute(pool)
        .await?;
    Ok(())
}

/// Give the stamp an `applied_at` of now, keeping its version and digest.
///
/// A database copied from another carries the other's stamp, its instant
/// included, and `applied_at` is the marker that tells one generation of a
/// tenant's schema from the one before it, so every copy takes an instant of
/// its own.
///
/// # Errors
///
/// Returns [`SchemaContractError::Database`] when the update fails.
pub async fn renew_stamp_instant<'e, E>(executor: E) -> Result<(), SchemaContractError>
where
    E: Executor<'e, Database = Postgres>,
{
    renewed_instant_statement().to_query().execute(executor).await?;
    Ok(())
}

/// Read the singleton, if the tenant carries one.
async fn read_stamp<'e, E>(executor: E) -> Result<Option<StampedContract>, SchemaContractError>
where
    E: Executor<'e, Database = Postgres>,
{
    let Some(row) = read_stamp_statement().to_query().fetch_optional(executor).await? else {
        return Ok(None);
    };
    StampedContract::read(Some(row.try_get("schema_version")?), Some(row.try_get("migrations_sha256")?))
}

/// The singleton stamp's version and digest as two scalar subqueries, for a
/// statement that reads the stamp beside other facts: each is `NULL` when the
/// database carries no stamp, and the statement fails when it has no
/// `schema_metadata` table.
pub(crate) fn stamp_subqueries() -> [SimpleExpr; 2] {
    [SchemaMetadata::SchemaVersion, SchemaMetadata::MigrationsSha256].map(|column| {
        scalar_subquery(
            Query::select()
                .column(column)
                .from(SchemaMetadata::Table)
                .and_where(Expr::col(SchemaMetadata::Singleton).eq(true))
                .to_owned(),
        )
    })
}

/// Read the migration history the tenant ledger records, up to the stamp.
///
/// The ledger is sqlx's own table, not part of the application schema, so it
/// is named by aliases rather than a schema iden.
fn applied_migrations_digest_statement(up_to_version: i64) -> SelectStatement {
    Query::select()
        .column(Alias::new("version"))
        .column(Alias::new("description"))
        .column(Alias::new("checksum"))
        .from(Alias::new(TENANT_LEDGER))
        .and_where(Expr::col(Alias::new("success")).eq(true))
        .and_where(Expr::col(Alias::new("version")).lte(up_to_version))
        .order_by(Alias::new("version"), Order::Asc)
        .to_owned()
}

/// Write the singleton stamp only if nothing has claimed it yet.
fn stamp_statement(version: i32, digest: String) -> Result<InsertStatement, SeaQueryError> {
    let mut statement = Query::insert();
    statement
        .into_table(SchemaMetadata::Table)
        .columns([
            SchemaMetadata::AppliedAt,
            SchemaMetadata::SchemaVersion,
            SchemaMetadata::Singleton,
            SchemaMetadata::MigrationsSha256,
        ])
        .values([Expr::current_timestamp(), version.into(), true.into(), digest.into()])?
        .on_conflict(OnConflict::column(SchemaMetadata::Singleton).do_nothing().to_owned());
    Ok(statement.clone())
}

/// Advance the existing singleton stamp to the contract just migrated to.
fn restamp_statement(version: i32, digest: String) -> UpdateStatement {
    Query::update()
        .table(SchemaMetadata::Table)
        .value(SchemaMetadata::AppliedAt, Expr::current_timestamp())
        .value(SchemaMetadata::SchemaVersion, version)
        .value(SchemaMetadata::MigrationsSha256, digest)
        .and_where(Expr::col(SchemaMetadata::Singleton).eq(true))
        .to_owned()
}

/// Set the singleton stamp's instant to the transaction's start.
fn renewed_instant_statement() -> UpdateStatement {
    Query::update()
        .table(SchemaMetadata::Table)
        .value(SchemaMetadata::AppliedAt, Expr::current_timestamp())
        .and_where(Expr::col(SchemaMetadata::Singleton).eq(true))
        .to_owned()
}

/// Read the singleton stamp's version and digest.
fn read_stamp_statement() -> SelectStatement {
    Query::select()
        .column(SchemaMetadata::SchemaVersion)
        .column(SchemaMetadata::MigrationsSha256)
        .from(SchemaMetadata::Table)
        .and_where(Expr::col(SchemaMetadata::Singleton).eq(true))
        .to_owned()
}

/// What one tenant's `schema_metadata` row claims about its schema.
///
/// Distinct from [`SchemaContract`] on purpose: that type is what the binary
/// requires and is always well-formed, while this one is read back from a
/// database that may have been stamped by another binary entirely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StampedContract {
    /// The version the row carries.
    version: SchemaVersion,
    /// The digest the row carries.
    digest: MigrationsDigest,
}

impl StampedContract {
    /// The stamp a row's `schema_version` and `migrations_sha256` columns hold,
    /// `None` when either is `NULL`, as when the database carries no stamp.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaContractError`] when the version or the digest is out of
    /// its domain.
    pub(crate) fn read(version: Option<i32>, digest: Option<String>) -> Result<Option<StampedContract>, SchemaContractError> {
        let (Some(version), Some(digest)) = (version, digest) else {
            return Ok(None);
        };
        Ok(Some(StampedContract {
            version: SchemaVersion::try_from(i64::from(version))?,
            digest: MigrationsDigest::try_from(digest.as_str())?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use crate::schema_contract::{
        contract::SchemaContract,
        error::SchemaContractError,
        migrations_digest::MigrationsDigest,
        schema_metadata::{
            StampedContract,
            applied_migrations_digest_statement,
            read_stamp_statement,
            refuse_on_mismatch,
            renewed_instant_statement,
            restamp_statement,
            stamp_statement,
        },
    };
    use pretty_assertions::assert_eq;
    use sea_query::PostgresQueryBuilder;
    use sqlx::migrate::{Migration, MigrationType, Migrator};
    use std::borrow::Cow;

    #[test]
    fn the_history_digest_reads_the_tenant_ledger_up_to_the_stamp_with_no_lower_bound() {
        let sql = applied_migrations_digest_statement(20).to_string(PostgresQueryBuilder);
        assert!(sql.contains(r#"FROM "_andromeda_tenant_migrations""#), "{sql}");
        assert!(sql.contains(r#""success" = TRUE"#), "{sql}");
        assert!(sql.contains(r#""version" <= 20"#), "{sql}");
        assert!(!sql.contains(">="), "no lower bound: {sql}");
        assert!(sql.contains(r#"ORDER BY "version""#), "{sql}");
    }

    #[test]
    fn the_first_stamp_yields_to_a_concurrent_writer() {
        let sql = stamp_statement(5, "digest".to_owned()).expect("arity").to_string(PostgresQueryBuilder);
        assert!(sql.contains(r#"INTO "schema_metadata""#), "{sql}");
        assert!(sql.contains(r#"ON CONFLICT ("singleton") DO NOTHING"#), "{sql}");
    }

    #[test]
    fn a_restamp_advances_the_single_row() {
        let sql = restamp_statement(6, "digest".to_owned()).to_string(PostgresQueryBuilder);
        assert!(sql.contains(r#"UPDATE "schema_metadata""#), "{sql}");
        assert!(sql.contains(r#""singleton" = TRUE"#), "{sql}");
    }

    #[test]
    fn a_renewed_stamp_changes_only_its_instant() {
        let sql = renewed_instant_statement().to_string(PostgresQueryBuilder);
        assert_eq!(sql, r#"UPDATE "schema_metadata" SET "applied_at" = CURRENT_TIMESTAMP WHERE "singleton" = TRUE"#);
    }

    #[test]
    fn the_stamp_read_targets_the_singleton() {
        let sql = read_stamp_statement().to_string(PostgresQueryBuilder);
        assert!(sql.contains(r#""schema_version""#) && sql.contains(r#""migrations_sha256""#), "{sql}");
        assert!(sql.contains(r#""singleton" = TRUE"#), "{sql}");
    }

    /// Build one resolved migration with the shape `migrate!()` produces.
    fn migration(version: i64, description: &'static str, sql: &'static str) -> Migration {
        Migration::new(
            version,
            Cow::Borrowed(description),
            MigrationType::ReversibleUp,
            sqlx::SqlStr::from_static(sql),
            false,
        )
    }

    /// The contract a migration set expresses, built the way `migrate!()`
    /// would build it but from an in-memory set instead of a filesystem walk.
    fn contract_of(migrations: Vec<Migration>) -> SchemaContract {
        let migrator = Migrator {
            migrations: Cow::Owned(migrations),
            ..Migrator::DEFAULT
        };
        match SchemaContract::of(&migrator) {
            Ok(contract) => contract,
            Err(error) => panic!("the fixture set has a contract: {error}"),
        }
    }

    /// A stamp that agrees with `contract` on both version and digest.
    fn matching_stamp(contract: &SchemaContract) -> StampedContract {
        StampedContract {
            version: contract.version(),
            digest: contract.digest(),
        }
    }

    #[test]
    fn a_stamp_that_matches_the_binarys_contract_on_version_and_digest_proceeds() {
        let contract = contract_of(vec![migration(5, "entities", "CREATE TABLE entities ()")]);
        let stamped = matching_stamp(&contract);

        assert!(refuse_on_mismatch(&stamped, &contract).is_ok(), "an agreeing stamp must not be refused");
    }

    #[test]
    fn a_stamp_with_a_different_version_is_refused_naming_both_versions() {
        let contract = contract_of(vec![migration(5, "entities", "CREATE TABLE entities ()")]);
        let behind_contract = contract_of(vec![migration(4, "entities", "CREATE TABLE entities ()")]);
        let stamped = StampedContract {
            version: behind_contract.version(),
            digest: contract.digest(),
        };

        match refuse_on_mismatch(&stamped, &contract) {
            Err(SchemaContractError::SchemaVersionMismatch { expected, found }) => {
                assert_eq!(expected, contract.version(), "the refusal must name what the binary requires");
                assert_eq!(found, behind_contract.version(), "the refusal must name what the tenant carries");
            }
            other => panic!("a version mismatch must refuse naming both versions: {other:?}"),
        }
    }

    #[test]
    fn a_stamp_with_the_right_version_but_a_different_digest_is_refused_naming_both_digests() {
        let contract = contract_of(vec![migration(5, "entities", "CREATE TABLE entities ()")]);
        let other_contract = contract_of(vec![migration(5, "entities", "CREATE TABLE entities (id UUID)")]);
        assert_eq!(
            other_contract.version(),
            contract.version(),
            "the fixture must isolate the digest as the only differing field"
        );
        let stamped = StampedContract {
            version: contract.version(),
            digest: other_contract.digest(),
        };

        match refuse_on_mismatch(&stamped, &contract) {
            Err(SchemaContractError::MigrationsDigestMismatch { expected, found }) => {
                assert_eq!(expected, contract.digest(), "the refusal must name the digest the binary requires");
                assert_eq!(found, other_contract.digest(), "the refusal must name the digest the tenant carries");
            }
            other => panic!("a digest mismatch must refuse naming both digests: {other:?}"),
        }
    }

    #[test]
    fn version_is_checked_before_digest_so_a_stamp_wrong_in_both_reports_the_version_mismatch() {
        let contract = contract_of(vec![migration(5, "entities", "CREATE TABLE entities ()")]);
        let behind = vec![migration(4, "entities", "CREATE TABLE entities ()")];
        let stamped = StampedContract {
            version: contract_of(behind.clone()).version(),
            digest: MigrationsDigest::of(&behind),
        };

        assert!(
            matches!(refuse_on_mismatch(&stamped, &contract), Err(SchemaContractError::SchemaVersionMismatch { .. })),
            "the version check must run first"
        );
    }
}
