//! Each branch's carrier census after the upgrade counts every Entity once
//! under each of its types for each name its instances carry: an Entity
//! holding two instances of a name counts once, an Entity of two types counts
//! under both, and a name an Entity lacks counts nothing for it. The live
//! branch and a Snapshot's count their own search rows.

use crate::fixtures::{
    current_state::{insert_entity, intern_attribute, intern_type},
    database_catalog::index_definition_in,
    rehearsal::at,
    snapshot_records::insert_snapshot,
    statements::{insert, integers, name, smallints},
    test_error::UpgradeTestError,
};
use andromeda_context_space::snapshot_branch::SnapshotBranch;
use andromeda_postgresql_branch::snapshot_schema_name;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Expr, Query};
use sqlx::PgPool;
use std::collections::BTreeMap;

/// The Snapshot whose branch holds Entities of its own.
const SNAPSHOT: &str = "urn:ngsi-ld:Snapshot:carriers";

/// The carrier census index, as the migration names it.
const INDEX: &str = "idx_entity_type_carrier_census_type_attribute";

/// The dictionary keys of the seeded types and names.
#[derive(Debug, Clone, Copy)]
struct Vocabulary {
    /// The key of the type `Vehicle`.
    vehicle: i32,
    /// The key of the type `Bus`.
    bus: i32,
    /// The key of `speed`.
    speed: i32,
    /// The key of `status`.
    status: i32,
}

/// The carriers each type and name nets to.
type Carriers = BTreeMap<(i32, i32), i64>;

/// Inserts the Entity `id` with a search row of `types` holding one instance,
/// of the Property family, per element of `instances`, as the sealed releases
/// wrote it: the names once each, sorted, and the instances in their stored
/// order.
async fn insert_searched_entity(pool: &PgPool, id: &str, types: &[i32], instances: &[i32]) -> Result<(), UpgradeTestError> {
    let entity_key = insert_entity(pool, id).await?;
    let mut carried = instances.to_vec();
    carried.sort_unstable();
    carried.dedup();
    let carried = carried;
    let kinds = vec![1_i16; instances.len()];
    insert(
        pool,
        "entity_search",
        vec![
            ("entity_key", Expr::val(entity_key)),
            ("entity_type_name_keys", integers(types)),
            ("attribute_name_keys", integers(&carried)),
            ("attribute_instance_name_keys", integers(instances)),
            ("attribute_instance_kinds", smallints(&kinds)),
        ],
    )
    .await
}

/// The carriers the ledger of the branch `pool` resolves to nets to, keys at
/// zero left out.
async fn carriers(pool: &PgPool) -> Result<Carriers, UpgradeTestError> {
    let select = Query::select()
        .columns([name("entity_type_name_key"), name("attribute_name_key"), name("carrier_delta")])
        .from(name("entity_type_carrier_census"))
        .to_owned();
    let rows = select.to_query_as::<(i32, i32, i64)>().fetch_all(pool).await?;
    let mut net = Carriers::new();
    for (entity_type, attribute, delta) in rows {
        *net.entry((entity_type, attribute)).or_insert(0) += delta;
    }
    net.retain(|_, carried| *carried != 0);
    Ok(net)
}

/// The definition `pg_indexes` gives the carrier census index of `schema`.
fn indexed_by_type_and_name(schema: &str) -> String {
    format!("CREATE INDEX {INDEX} ON {schema}.entity_type_carrier_census USING btree (entity_type_name_key, attribute_name_key)")
}

async fn each_branch_counts_every_entity_once_per_type_and_name_its_instances_carry(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let pool = database.pool();
    let vocabulary = Vocabulary {
        vehicle: intern_type(pool, "https://example.org/Vehicle").await?,
        bus: intern_type(pool, "https://example.org/Bus").await?,
        speed: intern_attribute(pool, "https://example.org/speed").await?,
        status: intern_attribute(pool, "https://example.org/status").await?,
    };
    let Vocabulary { vehicle, bus, speed, status } = vocabulary;
    insert_searched_entity(pool, "urn:ngsi-ld:Vehicle:001", &[vehicle], &[speed, speed, status]).await?;
    insert_searched_entity(pool, "urn:ngsi-ld:Vehicle:002", &[vehicle], &[status]).await?;
    insert_searched_entity(pool, "urn:ngsi-ld:Vehicle:003", &[bus, vehicle], &[speed]).await?;
    let snapshot = insert_snapshot(&database, SNAPSHOT, SnapshotBranch::Published, release).await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    insert_searched_entity(&branch, "urn:ngsi-ld:Vehicle:101", &[vehicle], &[speed, speed]).await?;
    branch.close().await;

    database.migrate_to_current().await?;

    let live: Carriers = BTreeMap::from([((vehicle, speed), 2), ((vehicle, status), 2), ((bus, speed), 1)]);
    assert_eq!(carriers(database.pool()).await?, live, "{vocabulary:?}");
    assert_eq!(
        index_definition_in(database.pool(), "public", INDEX).await?,
        Some(indexed_by_type_and_name("public"))
    );
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    let captured: Carriers = BTreeMap::from([((vehicle, speed), 1)]);
    assert_eq!(carriers(&branch).await?, captured, "{vocabulary:?}");
    let schema = snapshot_schema_name(snapshot, SnapshotBranch::Published);
    assert_eq!(index_definition_in(&branch, &schema, INDEX).await?, Some(indexed_by_type_and_name(&schema)));
    branch.close().await;
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_1!(each_branch_counts_every_entity_once_per_type_and_name_its_instances_carry);
