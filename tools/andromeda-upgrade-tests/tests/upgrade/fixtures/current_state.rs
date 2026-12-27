//! The rows of an Entity's current state as the sealed releases wrote them:
//! the dictionaries, the Entity, its search row, its type membership and its
//! attribute instances.

use crate::fixtures::{
    statements::{composites, document, insert, insert_returning, instant, integers, numeric, smallint, smallints},
    test_error::UpgradeTestError,
};
use andromeda_postgresql_seaquery::{
    pg_type::PostgresType,
    postgis::{repaired_when_invalid, st_geom_from_text_wgs84},
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use sea_query::{Expr, Func, SimpleExpr};
use sonic_rs::Value;
use sqlx::PgPool;

/// The instant every seeded row was created and modified at.
const WRITTEN_AT: &str = "2025-01-27T21:00:00Z";

/// The longest String, in bytes, a row holds in `value_string`; a longer one
/// sits in `value_long_text`.
pub(crate) const STRING_BOUND: usize = 2048;

/// Adds `iri` to the attribute name dictionary and returns its key.
pub(crate) async fn intern_attribute(pool: &PgPool, iri: &str) -> Result<i32, UpgradeTestError> {
    insert_returning::<i32>(pool, "attribute_names", "attribute_name_key", vec![("name", Expr::val(iri))]).await
}

/// Adds `iri` to the entity type name dictionary and returns its key.
pub(crate) async fn intern_type(pool: &PgPool, iri: &str) -> Result<i32, UpgradeTestError> {
    insert_returning::<i32>(pool, "entity_type_names", "entity_type_name_key", vec![("name", Expr::val(iri))]).await
}

/// Inserts an Entity identified by `id` and returns its key.
pub(crate) async fn insert_entity(pool: &PgPool, id: &str) -> Result<i64, UpgradeTestError> {
    insert_returning::<i64>(pool, "entities", "entity_key", entity_row(id)).await
}

/// Inserts an Entity identified by `id` whose Temporal Evolution its identity
/// row records under `type_keys`, and returns its key.
pub(crate) async fn insert_evolving_entity(pool: &PgPool, id: &str, type_keys: &[i32]) -> Result<i64, UpgradeTestError> {
    let mut row = entity_row(id);
    row.extend([
        ("evolution_created_at", instant(WRITTEN_AT)),
        ("evolution_modified_at", instant(WRITTEN_AT)),
        ("evolution_type_name_keys", integers(type_keys)),
    ]);
    insert_returning::<i64>(pool, "entities", "entity_key", row).await
}

/// The identity row of an Entity identified by `id`, created and modified at
/// [`WRITTEN_AT`].
fn entity_row(id: &str) -> Vec<(&'static str, SimpleExpr)> {
    vec![("created_at", instant(WRITTEN_AT)), ("modified_at", instant(WRITTEN_AT)), ("id", Expr::val(id))]
}

/// Inserts the search row of an Entity of `type_keys` holding one instance of
/// each attribute of `attribute_keys`, all of the Property family.
pub(crate) async fn insert_entity_search(pool: &PgPool, entity_key: i64, type_keys: &[i32], attribute_keys: &[i32]) -> Result<(), UpgradeTestError> {
    let kinds = vec![1_i16; attribute_keys.len()];
    insert(
        pool,
        "entity_search",
        vec![
            ("entity_key", Expr::val(entity_key)),
            ("entity_type_name_keys", integers(type_keys)),
            ("attribute_name_keys", integers(attribute_keys)),
            ("attribute_instance_name_keys", integers(attribute_keys)),
            ("attribute_instance_kinds", smallints(&kinds)),
        ],
    )
    .await
}

/// Inserts the search row of an Entity of `type_keys` holding one `GeoProperty`
/// instance of `location_key`, its default `location` hoisted as the geometry
/// `wkt` reads: as written, or its `ST_MakeValid` form where the written one is
/// invalid.
pub(crate) async fn insert_located_entity_search(
    pool: &PgPool,
    entity_key: i64,
    type_keys: &[i32],
    location_key: i32,
    wkt: &str,
) -> Result<(), UpgradeTestError> {
    let written = || st_geom_from_text_wgs84(Expr::val(wkt));
    insert(
        pool,
        "entity_search",
        vec![
            ("entity_key", Expr::val(entity_key)),
            ("entity_type_name_keys", integers(type_keys)),
            ("attribute_name_keys", integers(&[location_key])),
            ("attribute_instance_name_keys", integers(&[location_key])),
            ("attribute_instance_kinds", smallints(&[3])),
            ("location", Func::coalesce([repaired_when_invalid(written()), written()]).into()),
        ],
    )
    .await
}

/// Records that the Entity `id` carries `type_key` in its current state and
/// its Temporal Evolution.
pub(crate) async fn insert_type_member(pool: &PgPool, entity_key: i64, type_key: i32, id: &str) -> Result<(), UpgradeTestError> {
    insert(
        pool,
        "entity_type_members",
        vec![
            ("entity_key", Expr::val(entity_key)),
            ("entity_type_name_key", Expr::val(type_key)),
            ("is_current_member", Expr::val(true)),
            ("is_evolution_member", Expr::val(true)),
            ("id", Expr::val(id)),
        ],
    )
    .await
}

/// Inserts a Property instance holding the number 21 beside `sub_attributes`.
pub(crate) async fn insert_number_attribute(
    pool: &PgPool,
    entity_key: i64,
    attribute_key: i32,
    ordinal: i32,
    sub_attributes: &[Value],
) -> Result<(), UpgradeTestError> {
    let mut row = number_instance_row(entity_key, attribute_key, ordinal);
    if !sub_attributes.is_empty() {
        row.push(("sub_attributes", composites(PostgresType::SubAttribute, sub_attributes)));
    }
    insert(pool, "current_attributes", row).await
}

/// Inserts a Property instance holding the number 21 whose `expiresAt` is
/// `expires_at`, an instant the clock has passed.
pub(crate) async fn insert_expired_number_attribute(pool: &PgPool, entity_key: i64, attribute_key: i32, expires_at: &str) -> Result<(), UpgradeTestError> {
    let mut row = number_instance_row(entity_key, attribute_key, 0);
    row.push(("expires_at", instant(expires_at)));
    insert(pool, "current_attributes", row).await
}

/// The columns of a Property instance holding the number 21.
fn number_instance_row(entity_key: i64, attribute_key: i32, ordinal: i32) -> Vec<(&'static str, SimpleExpr)> {
    let mut row = instance_row(entity_key, attribute_key, ordinal);
    row.push(("value_kind", smallint(1)));
    row.push(("value_number", numeric("21")));
    row
}

/// Inserts a `GeoProperty` instance holding the geometry `wkt` at the grain
/// `dataset_key`, the empty one for a default instance, its `ST_MakeValid`
/// form beside it where `wkt` is invalid.
pub(crate) async fn insert_geometry_attribute(
    pool: &PgPool,
    entity_key: i64,
    attribute_key: i32,
    dataset_key: &str,
    wkt: &str,
) -> Result<(), UpgradeTestError> {
    insert(pool, "current_attributes", geometry_row(entity_key, attribute_key, dataset_key, wkt)).await
}

/// Inserts the default `location` instance of `location_key` holding the
/// geometry `wkt`, its `ST_MakeValid` form beside it where `wkt` is invalid,
/// marked as `release` marked the row its search row hoists.
pub(crate) async fn insert_hoisted_geometry_attribute(
    pool: &PgPool,
    release: SealedRelease,
    entity_key: i64,
    location_key: i32,
    wkt: &str,
) -> Result<(), UpgradeTestError> {
    let mut row = geometry_row(entity_key, location_key, "", wkt);
    row.extend(hoisted_mark(release));
    insert(pool, "current_attributes", row).await
}

/// The columns of a `GeoProperty` instance at the grain `dataset_key` holding
/// the geometry `wkt`, its `ST_MakeValid` form beside it where `wkt` is
/// invalid.
fn geometry_row(entity_key: i64, attribute_key: i32, dataset_key: &str, wkt: &str) -> Vec<(&'static str, SimpleExpr)> {
    let written = || st_geom_from_text_wgs84(Expr::val(wkt));
    let mut row = geo_property_row(entity_key, attribute_key, dataset_key);
    row.push(("value_kind", smallint(4)));
    row.push(("value_geometry", written()));
    row.push(("value_geometry_valid", repaired_when_invalid(written())));
    row
}

/// Inserts the default instance of a `GeoProperty` whose geometry is written
/// as the JSON string `text` (clause 4.7.2), held under the string kind.
pub(crate) async fn insert_encoded_geometry_attribute(pool: &PgPool, entity_key: i64, attribute_key: i32, text: &str) -> Result<(), UpgradeTestError> {
    insert(pool, "current_attributes", encoded_geometry_row(entity_key, attribute_key, text)).await
}

/// Inserts the default instance of a `GeoProperty` whose geometry is written
/// as the JSON string `text`, held under the string kind beside
/// `sub_attributes`.
pub(crate) async fn insert_encoded_geometry_attribute_beside(
    pool: &PgPool,
    entity_key: i64,
    attribute_key: i32,
    text: &str,
    sub_attributes: &[Value],
) -> Result<(), UpgradeTestError> {
    let mut row = encoded_geometry_row(entity_key, attribute_key, text);
    row.push(("sub_attributes", composites(PostgresType::SubAttribute, sub_attributes)));
    insert(pool, "current_attributes", row).await
}

/// Inserts a Property instance holding the String `text`.
pub(crate) async fn insert_string_attribute(pool: &PgPool, entity_key: i64, attribute_key: i32, ordinal: i32, text: &str) -> Result<(), UpgradeTestError> {
    let mut row = instance_row(entity_key, attribute_key, ordinal);
    row.push(("value_kind", smallint(2)));
    row.push(("value_string", Expr::val(text)));
    insert(pool, "current_attributes", row).await
}

/// Inserts the default `location` instance of `location_key` whose geometry
/// is written as the JSON string `text`, marked as `release` marked the row
/// its search row hoists.
pub(crate) async fn insert_hoisted_encoded_geometry_attribute(
    pool: &PgPool,
    release: SealedRelease,
    entity_key: i64,
    location_key: i32,
    text: &str,
) -> Result<(), UpgradeTestError> {
    let mut row = encoded_geometry_row(entity_key, location_key, text);
    row.extend(hoisted_mark(release));
    insert(pool, "current_attributes", row).await
}

/// The columns of the default instance of a `GeoProperty` whose geometry is
/// written as the JSON string `text`: the string kind, the text in
/// `value_string`, or in `value_long_text` past [`STRING_BOUND`].
fn encoded_geometry_row(entity_key: i64, attribute_key: i32, text: &str) -> Vec<(&'static str, SimpleExpr)> {
    let mut row = geo_property_row(entity_key, attribute_key, "");
    row.push(("value_kind", smallint(2)));
    let column = if text.len() > STRING_BOUND { "value_long_text" } else { "value_string" };
    row.push((column, Expr::val(text)));
    row
}

/// The mark `release` gave the row of a default `location` instance its
/// search row hoists: a release from v1.1.1 on marks it, and an earlier one wrote no mark,
/// which the upgrade adds.
fn hoisted_mark(release: SealedRelease) -> Option<(&'static str, SimpleExpr)> {
    match release {
        SealedRelease::V1_0_0 | SealedRelease::V1_1_0 => None,
        SealedRelease::V1_1_1 | SealedRelease::V1_1_2 => Some(("is_hoisted", Expr::val(true))),
    }
}

/// The columns of a `GeoProperty` instance at the grain `dataset_key`.
fn geo_property_row(entity_key: i64, attribute_key: i32, dataset_key: &str) -> Vec<(&'static str, SimpleExpr)> {
    let mut row = instance_row(entity_key, attribute_key, 0);
    row.retain(|(column, _)| !matches!(*column, "attribute_kind" | "dataset_key"));
    row.push(("attribute_kind", smallint(3)));
    row.push(("dataset_key", Expr::val(dataset_key)));
    row
}

/// Inserts a Property instance whose value is the expanded object `object`,
/// carrying `seals` as v1.0.0 stored them beside the value.
pub(crate) async fn insert_object_attribute(
    pool: &PgPool,
    entity_key: i64,
    attribute_key: i32,
    ordinal: i32,
    object: &Value,
    seals: &Value,
) -> Result<(), UpgradeTestError> {
    let mut row = object_instance_row(entity_key, attribute_key, ordinal, object);
    row.push(("proof_seals", document(seals)));
    insert(pool, "current_attributes", row).await
}

/// Inserts a Property instance whose value is the expanded object `object`,
/// a structured value, several values or a JSON literal alike.
pub(crate) async fn insert_value_object_attribute(pool: &PgPool, entity_key: i64, attribute_key: i32, object: &Value) -> Result<(), UpgradeTestError> {
    insert(pool, "current_attributes", object_instance_row(entity_key, attribute_key, 0, object)).await
}

/// The columns of a Property instance holding the expanded object `object`.
fn object_instance_row(entity_key: i64, attribute_key: i32, ordinal: i32, object: &Value) -> Vec<(&'static str, SimpleExpr)> {
    let mut row = instance_row(entity_key, attribute_key, ordinal);
    row.push(("value_kind", smallint(5)));
    row.push(("value_object", document(object)));
    row
}

/// A Property scalar as a sealed release stored it beside the literal's own
/// datatype and a `valueType`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DeclaredScalar<'a> {
    /// The value kind code: 2 string, 10 declared number, 11 declared Boolean.
    pub(crate) kind: i16,
    /// `value_number`, as `numeric` text.
    pub(crate) number: Option<&'a str>,
    /// `value_string`.
    pub(crate) string: Option<&'a str>,
    /// `value_boolean`.
    pub(crate) flag: Option<bool>,
    /// The `entity_type_names` key of the literal's own datatype.
    pub(crate) datatype_key: i32,
    /// The `entity_type_names` key of the `valueType`.
    pub(crate) value_type_key: i32,
}

impl DeclaredScalar<'_> {
    /// The value columns of the scalar, its datatype and its `valueType`.
    pub(crate) fn columns(&self) -> Vec<(&'static str, SimpleExpr)> {
        let mut columns = vec![
            ("value_kind", smallint(self.kind)),
            ("value_datatype_key", Expr::val(self.datatype_key)),
            ("value_type_key", Expr::val(self.value_type_key)),
        ];
        columns.extend(self.number.map(|number| ("value_number", numeric(number))));
        columns.extend(self.string.map(|string| ("value_string", Expr::val(string))));
        columns.extend(self.flag.map(|flag| ("value_boolean", Expr::val(flag))));
        columns
    }
}

/// Inserts a Property instance at `ordinal` holding `scalar`.
pub(crate) async fn insert_declared_scalar_attribute(
    pool: &PgPool,
    entity_key: i64,
    attribute_key: i32,
    ordinal: i32,
    scalar: &DeclaredScalar<'_>,
) -> Result<(), UpgradeTestError> {
    let mut row = instance_row(entity_key, attribute_key, ordinal);
    row.extend(scalar.columns());
    insert(pool, "current_attributes", row).await
}

/// Inserts an instance of the family `attribute_kind` at `ordinal` whose
/// structured value is the stored JSON `object`, beside the `valueType` key
/// `value_type_key`.
pub(crate) async fn insert_declared_object_attribute(
    pool: &PgPool,
    entity_key: i64,
    attribute_key: i32,
    ordinal: i32,
    attribute_kind: i16,
    object: &Value,
    value_type_key: i32,
) -> Result<(), UpgradeTestError> {
    let mut row = object_instance_row(entity_key, attribute_key, ordinal, object);
    row.retain(|(column, _)| *column != "attribute_kind");
    row.push(("attribute_kind", smallint(attribute_kind)));
    row.push(("value_type_key", Expr::val(value_type_key)));
    insert(pool, "current_attributes", row).await
}

/// The columns every instance shares: its grain, its times and its family.
fn instance_row(entity_key: i64, attribute_key: i32, ordinal: i32) -> Vec<(&'static str, SimpleExpr)> {
    vec![
        ("entity_key", Expr::val(entity_key)),
        ("created_at", instant(WRITTEN_AT)),
        ("modified_at", instant(WRITTEN_AT)),
        ("attribute_name_key", Expr::val(attribute_key)),
        ("ordinal", Expr::val(ordinal)),
        ("attribute_kind", smallint(1)),
        ("dataset_key", Expr::val("")),
    ]
}
