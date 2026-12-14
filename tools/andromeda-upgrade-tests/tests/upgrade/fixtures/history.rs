//! The temporal rows of an Entity as the sealed releases wrote them: one
//! stream per attribute grain, the history rows of a stream, observations and
//! deletions alike, and the claims a client-supplied instance identifier
//! takes.

use crate::fixtures::{
    current_state::DeclaredScalar,
    statements::{composites, insert, insert_returning, instant, name, numeric, smallint, uuid},
    test_error::UpgradeTestError,
};
use andromeda_postgresql_seaquery::{
    bit_string::{bit_union, single_bit},
    pg_type::PostgresType,
    postgis::st_geom_from_text_wgs84,
    statement::Statement,
};
use sea_query::{Expr, ExprTrait, Query, SimpleExpr};
use sonic_rs::Value;
use sqlx::PgPool;
use uuid::Uuid;

/// The write clock of the seeded history: a row recorded at this instant lands
/// in the chunk whose seven days hold it.
pub(crate) const RECORDED_AT: &str = "2025-01-27T21:00:00Z";

/// How the instance a history row records is identified.
pub(crate) enum InstanceIdentity<'text> {
    /// An identifier the broker minted, written as a UUID.
    Generated(&'text str),
    /// An identifier the client supplied, written as received.
    Verbatim(&'text str),
}

/// Inserts the stream of the default instance of `attribute_key` and returns
/// its key.
pub(crate) async fn insert_stream(pool: &PgPool, entity_key: i64, attribute_key: i32) -> Result<i64, UpgradeTestError> {
    insert_returning::<i64>(
        pool,
        "temporal_attribute_streams",
        "stream_key",
        vec![
            ("entity_key", Expr::val(entity_key)),
            ("attribute_name_key", Expr::val(attribute_key)),
            ("dataset_key", Expr::val("")),
        ],
    )
    .await
}

/// Records one observation of the number 21 on `stream_key`, observed when it
/// was recorded at `recorded_at`, beside `sub_attributes`.
pub(crate) async fn insert_history_row(
    pool: &PgPool,
    stream_key: i64,
    recorded_at: &str,
    identity: &InstanceIdentity<'_>,
    sub_attributes: &[Value],
) -> Result<(), UpgradeTestError> {
    let mut row = vec![
        ("recorded_at", instant(recorded_at)),
        ("write_id", uuid("00000000-0000-4000-8000-0000000000a1")),
        ("stream_key", Expr::val(stream_key)),
        ("write_ordinal", Expr::val(0_i32)),
        ("attribute_kind", smallint(1)),
        ("value_kind", smallint(1)),
        ("observed_at", instant(recorded_at)),
        ("value_number", numeric("21")),
    ];
    match identity {
        InstanceIdentity::Generated(instance) => row.push(("generated_instance_id", uuid(instance))),
        InstanceIdentity::Verbatim(instance) => row.push(("verbatim_instance_id", Expr::val(*instance))),
    }
    if !sub_attributes.is_empty() {
        row.push(("sub_attributes", composites(PostgresType::SubAttribute, sub_attributes)));
    }
    insert(pool, "attribute_history", row).await
}

/// Records one observation of `scalar` on `stream_key` at `recorded_at`.
pub(crate) async fn insert_declared_history_row(
    pool: &PgPool,
    stream_key: i64,
    recorded_at: &str,
    scalar: &DeclaredScalar<'_>,
) -> Result<(), UpgradeTestError> {
    let mut row = vec![
        ("recorded_at", instant(recorded_at)),
        ("write_id", uuid("00000000-0000-4000-8000-0000000000a2")),
        ("stream_key", Expr::val(stream_key)),
        ("write_ordinal", Expr::val(0_i32)),
        ("attribute_kind", smallint(1)),
        ("observed_at", instant(recorded_at)),
        ("generated_instance_id", uuid("00000000-0000-4000-8000-0000000000a3")),
    ];
    row.extend(scalar.columns());
    insert(pool, "attribute_history", row).await
}

/// The width of a stream's shape mask, one bit per combination of family and
/// value shape.
const SHAPE_MASK_WIDTH: u16 = 80;

/// Records on `stream_key` that its instances hold the combination of family
/// and value shape the bit `bit` of its shape mask stands for.
pub(crate) async fn record_shape(pool: &PgPool, stream_key: i64, bit: i32) -> Result<(), UpgradeTestError> {
    let update = Query::update()
        .table(name("temporal_attribute_streams"))
        .value(
            name("shape_mask"),
            bit_union(Expr::col(name("shape_mask")), single_bit(SHAPE_MASK_WIDTH, Expr::val(bit))),
        )
        .and_where(Expr::col(name("stream_key")).eq(stream_key))
        .to_owned();
    update.to_query().execute(pool).await?;
    Ok(())
}

/// One `GeoProperty` observation a history row records.
pub(crate) struct GeometryObservation<'text> {
    /// When the row was recorded, on the write clock.
    pub(crate) recorded_at: &'text str,
    /// When the geometry was observed, `None` for an instance carrying no
    /// `observedAt`.
    pub(crate) observed_at: Option<&'text str>,
    /// The geometry, as WKT in WGS 84.
    pub(crate) wkt: &'text str,
    /// The great-circle reach recorded beside the geometry, as WKT in WGS 84,
    /// `None` for a geometry that has none.
    pub(crate) reach: Option<&'text str>,
}

/// Records `observation` on `stream_key` as an instance of a `GeoProperty`,
/// identified by a broker-minted identifier of its own.
pub(crate) async fn insert_geometry_history_row(pool: &PgPool, stream_key: i64, observation: &GeometryObservation<'_>) -> Result<(), UpgradeTestError> {
    let instance = Uuid::new_v4().to_string();
    let mut row = vec![
        ("recorded_at", instant(observation.recorded_at)),
        ("write_id", uuid(&instance)),
        ("stream_key", Expr::val(stream_key)),
        ("write_ordinal", Expr::val(0_i32)),
        ("attribute_kind", smallint(3)),
        ("value_kind", smallint(4)),
        ("value_geometry", st_geom_from_text_wgs84(Expr::val(observation.wkt))),
        ("generated_instance_id", uuid(&instance)),
    ];
    if let Some(observed_at) = observation.observed_at {
        row.push(("observed_at", instant(observed_at)));
    }
    if let Some(reach) = observation.reach {
        row.push(("value_geometry_reach", st_geom_from_text_wgs84(Expr::val(reach))));
    }
    insert(pool, "attribute_history", row).await
}

/// Records a deletion of the broker-minted `instance` on `stream_key` at
/// `recorded_at`, beside `members`. A tombstone carries `deletedAt` and no
/// `createdAt`.
pub(crate) async fn insert_tombstone(
    pool: &PgPool,
    stream_key: i64,
    recorded_at: &str,
    instance: &str,
    members: Vec<(&str, SimpleExpr)>,
) -> Result<(), UpgradeTestError> {
    let mut row = vec![
        ("recorded_at", instant(recorded_at)),
        ("write_id", uuid(instance)),
        ("stream_key", Expr::val(stream_key)),
        ("write_ordinal", Expr::val(0_i32)),
        ("attribute_kind", smallint(1)),
        ("value_kind", smallint(0)),
        ("deleted_at", instant(recorded_at)),
        ("generated_instance_id", uuid(instance)),
    ];
    row.extend(members);
    insert(pool, "attribute_history", row).await
}

/// Takes the claim a client-supplied instance identifier holds on
/// `attribute_key` of the Entity.
pub(crate) async fn insert_claim(pool: &PgPool, entity_key: i64, attribute_key: i32, instance: &str) -> Result<(), UpgradeTestError> {
    insert(
        pool,
        "attribute_history_instance_claims",
        vec![
            ("entity_key", Expr::val(entity_key)),
            ("attribute_name_key", Expr::val(attribute_key)),
            ("verbatim_instance_id", Expr::val(instance)),
        ],
    )
    .await
}
