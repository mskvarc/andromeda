//! The Context Source Registrations v1.0.0 stored, and the Context Source
//! Property document this build writes for each.

use crate::fixtures::{
    statements::{document, insert, instant, name, smallint},
    test_error::UpgradeTestError,
};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_postgresql_seaquery::{
    pg_array::nullable_array,
    pg_type::PostgresType,
    postgis::st_geom_from_text_wgs84,
    statement::Statement,
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use sea_query::{Expr, ExprTrait, Query};
use sonic_rs::{JsonValueTrait, Value, json};
use sqlx::PgPool;

/// The rows one statement of [`insert_duration_registrations`] writes, so no
/// bound array grows past what one message carries comfortably.
const ROWS_PER_STATEMENT: usize = 50_000;

/// The members of a registration whose document v1.0.0 wrote otherwise than
/// this build: each time interval, under its core name and its expanded name.
const TIME_INTERVALS: [(&str, &str); 2] = [
    ("managementInterval", "https://uri.etsi.org/ngsi-ld/managementInterval"),
    ("observationInterval", "https://uri.etsi.org/ngsi-ld/observationInterval"),
];

/// A registration `id` in the form a client writes it, of one entity type at
/// one endpoint, with nothing else declared; a test adds the members it
/// exercises.
pub(crate) fn client_registration(id: &str) -> Value {
    json!({
        "id": id,
        "type": "ContextSourceRegistration",
        "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
        "endpoint": "https://source.example.com/",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-02T00:00:00Z"
    })
}

/// The Context Source Property document this build writes for
/// `registration`, a registration in the form a client writes it.
pub(crate) fn written_document(registration: &Value) -> Result<Value, UpgradeTestError> {
    let registration: ContextSourceRegistration = sonic_rs::from_value(registration)?;
    let document = registration.property_members().document()?;
    Ok(sonic_rs::from_str(document.into_literal().text())?)
}

/// The Context Source Property document v1.0.0 stored for `registration`: the
/// one this build writes, with each time interval as the registration itself
/// writes it, its instants plain strings.
pub(crate) fn stored_by_v1_0_0(registration: &Value) -> Result<Value, UpgradeTestError> {
    let model: ContextSourceRegistration = sonic_rs::from_value(registration)?;
    let written = sonic_rs::to_value(&model)?;
    let mut document = written_document(registration)?;
    for (name, iri) in TIME_INTERVALS {
        if let Some(interval) = written.get(name) {
            document[iri] = interval.clone();
        }
    }
    Ok(document)
}

/// Inserts the row of a registration `id` as v1.0.0 wrote it, holding
/// `properties` as its Context Source Property document; the other columns
/// hold what the document needs no column for.
pub(crate) async fn insert_registration(pool: &PgPool, id: &str, properties: &Value) -> Result<(), UpgradeTestError> {
    insert(
        pool,
        "context_source_registrations",
        vec![
            ("id", Expr::val(id)),
            ("endpoint", Expr::val("https://source.example.com/")),
            ("mode", smallint(1)),
            ("is_management_declared", Expr::val(false)),
            ("context_source_properties", document(properties)),
        ],
    )
    .await
}

/// Inserts the row of a registration `id` whose `management` sets `localOnly`,
/// written at `modified_at`, with nothing else declared.
pub(crate) async fn insert_local_only_registration(pool: &PgPool, id: &str, modified_at: &str) -> Result<(), UpgradeTestError> {
    insert(
        pool,
        "context_source_registrations",
        vec![
            ("id", Expr::val(id)),
            ("endpoint", Expr::val("https://source.example.com/")),
            ("mode", smallint(1)),
            ("is_management_declared", Expr::val(true)),
            ("management_local_only", Expr::val(true)),
            ("created_at", instant(modified_at)),
            ("modified_at", instant(modified_at)),
            ("context_source_properties", document(&json!({}))),
        ],
    )
    .await
}

/// Inserts the row of a registration `id` storing the positions of its
/// `location` and its `observationSpace`, each given as well-known text and
/// `None` for a geometry the row stores no positions of, as a sealed release
/// wrote them, holding `properties` as its Context Source Property document.
/// The repaired forms and the great-circle reaches are left empty, as no
/// reader of the geometry members reads them.
pub(crate) async fn insert_located_registration(
    pool: &PgPool,
    id: &str,
    properties: &Value,
    location: Option<&str>,
    observation_space: Option<&str>,
) -> Result<(), UpgradeTestError> {
    let positions = |text: Option<&str>| text.map_or_else(|| Expr::val(None::<String>), |text| st_geom_from_text_wgs84(Expr::val(text)));
    insert(
        pool,
        "context_source_registrations",
        vec![
            ("id", Expr::val(id)),
            ("endpoint", Expr::val("https://source.example.com/")),
            ("mode", smallint(1)),
            ("is_management_declared", Expr::val(false)),
            ("location", positions(location)),
            ("observation_space", positions(observation_space)),
            ("context_source_properties", document(properties)),
        ],
    )
    .await
}

/// The `management.cooldown` and `management.timeout` of a registration, in
/// whole milliseconds, as a sealed release stored them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StoredPeriods {
    /// `management.cooldown`.
    pub(crate) cooldown: i64,
    /// `management.timeout`.
    pub(crate) timeout: i64,
}

/// Inserts the row of a registration `id` declaring a `management` of
/// `periods`, as a sealed release wrote it, holding `properties` as its
/// Context Source Property document.
pub(crate) async fn insert_managed_registration(pool: &PgPool, id: &str, properties: &Value, periods: StoredPeriods) -> Result<(), UpgradeTestError> {
    insert(
        pool,
        "context_source_registrations",
        vec![
            ("id", Expr::val(id)),
            ("endpoint", Expr::val("https://source.example.com/")),
            ("mode", smallint(1)),
            ("is_management_declared", Expr::val(true)),
            ("management_cooldown", Expr::val(periods.cooldown)),
            ("management_timeout", Expr::val(periods.timeout)),
            ("context_source_properties", document(properties)),
        ],
    )
    .await
}

/// A registration a sealed release stored, with the ISO 8601 duration texts
/// it stored in their own columns.
#[derive(Debug, Clone)]
pub(crate) struct DurationRow {
    /// The registration's identifier.
    pub(crate) id: String,
    /// The stored `refreshRate`, if the registration declares one.
    pub(crate) refresh_rate: Option<String>,
    /// The stored `management.cacheDuration`; a registration holding one
    /// declares `management`.
    pub(crate) cache_duration: Option<String>,
}

/// The source columns a batch of [`DurationRow`]s is unnested into.
fn duration_columns() -> [UnnestColumn; 3] {
    [
        UnnestColumn::new(name("row_id"), PostgresType::TextArray),
        UnnestColumn::new(name("row_refresh_rate"), PostgresType::TextArray),
        UnnestColumn::new(name("row_cache_duration"), PostgresType::TextArray),
    ]
}

/// Inserts one registration per row of `rows`, as a sealed release wrote it,
/// each holding `properties` as its Context Source Property document and the
/// row's duration texts, a statement per [`ROWS_PER_STATEMENT`] rows.
pub(crate) async fn insert_duration_registrations(pool: &PgPool, properties: &Value, rows: &[DurationRow]) -> Result<(), UpgradeTestError> {
    for batch in rows.chunks(ROWS_PER_STATEMENT) {
        let columns = duration_columns();
        let source = name("duration_rows");
        let column = |field: &str| Expr::col((source.clone(), name(field)));
        let ids = nullable_array(batch.iter().map(|row| Some(row.id.clone())));
        let refresh_rates = nullable_array(batch.iter().map(|row| row.refresh_rate.clone()));
        let cache_durations = nullable_array(batch.iter().map(|row| row.cache_duration.clone()));
        let rows = Query::select()
            .expr(column("row_id"))
            .expr(Expr::val("https://source.example.com/"))
            .expr(smallint(1))
            .expr(column("row_cache_duration").is_not_null())
            .expr(document(properties))
            .expr(column("row_refresh_rate"))
            .expr(column("row_cache_duration"))
            .from_function(
                unnest_call([(&columns[0], ids), (&columns[1], refresh_rates), (&columns[2], cache_durations)]),
                source.clone(),
            )
            .to_owned();
        let statement = Query::insert()
            .into_table(name("context_source_registrations"))
            .columns([
                name("id"),
                name("endpoint"),
                name("mode"),
                name("is_management_declared"),
                name("context_source_properties"),
                name("refresh_rate"),
                name("management_cache_duration"),
            ])
            .select_from(rows)?
            .to_owned();
        UnnestAliased::new(statement).with_columns(source, &columns).to_query().execute(pool).await?;
    }
    Ok(())
}
