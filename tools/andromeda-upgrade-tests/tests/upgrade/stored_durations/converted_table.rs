//! The stored durations of the conversion table carry across as their fields:
//! a fraction on several elements carries field by field, a part finer than
//! a microsecond is rounded to the nearest, a half away from zero, a text past
//! a bound is removed, and a registration declaring no `management` holds no
//! cache duration.

use crate::{
    fixtures::{
        registrations::{DurationRow, insert_duration_registrations, written_document},
        rehearsal::at,
        snapshot_records::insert_lifetime_records,
        statements::read_intervals,
        test_error::UpgradeTestError,
    },
    stored_durations::oracle::Fields,
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sonic_rs::json;
use sqlx::postgres::types::PgInterval;

/// The largest finite `f32`, as its shortest decimal is written.
const LARGEST: &str = "P340282350000000000000000000000000000000D";

/// Each stored `refreshRate` and the months, days and microseconds it carries
/// across as, `None` where the conversion removes it.
const REFRESH_RATES: [(&str, Option<Fields>); 12] = [
    ("P1.5DT2H", Some(Fields::new(0, 1, 50_400_000_000))),
    ("P1.5M2D", Some(Fields::new(1, 17, 0))),
    ("P0.1Y", Some(Fields::new(1, 6, 0))),
    ("P0.1Y0.9M", Some(Fields::new(2, 3, 0))),
    ("P0.55M0.75D", Some(Fields::new(0, 17, 21_600_000_000))),
    ("P16777216D", Some(Fields::new(0, 16_777_216, 0))),
    ("PT1.2345679S", Some(Fields::new(0, 0, 1_234_568))),
    ("PT0.0000005S", Some(Fields::new(0, 0, 1))),
    ("PT0.00000049S", Some(Fields::new(0, 0, 0))),
    ("PT0S", Some(Fields::new(0, 0, 0))),
    ("P178956970Y", Some(Fields::new(2_147_483_640, 0, 0))),
    (LARGEST, None),
];

/// The fields of each stored interval of `intervals`.
fn fields(intervals: &[Option<PgInterval>]) -> Vec<Option<Fields>> {
    intervals.iter().map(|interval| interval.as_ref().map(Fields::of_interval)).collect()
}

async fn the_table_carries_across_as_its_fields(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let properties = written_document(&json!({
        "id": "urn:ngsi-ld:ContextSourceRegistration:table",
        "type": "ContextSourceRegistration",
        "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
        "endpoint": "https://source.example.com/",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-02T00:00:00Z"
    }))?;
    let mut rows: Vec<DurationRow> = REFRESH_RATES
        .iter()
        .enumerate()
        .map(|(index, (text, _))| DurationRow {
            id: format!("urn:ngsi-ld:ContextSourceRegistration:table-{index:02}"),
            refresh_rate: Some((*text).to_owned()),
            cache_duration: None,
        })
        .collect();
    rows.push(DurationRow {
        id: "urn:ngsi-ld:ContextSourceRegistration:table-managed".to_owned(),
        refresh_rate: None,
        cache_duration: Some("P0.25DT1H".to_owned()),
    });
    insert_duration_registrations(database.pool(), &properties, &rows).await?;
    let records = [
        ("urn:ngsi-ld:Snapshot:table-1".to_owned(), Some("P1.5DT2H".to_owned())),
        ("urn:ngsi-ld:Snapshot:table-2".to_owned(), Some(LARGEST.to_owned())),
    ];
    insert_lifetime_records(database.pool(), &records).await?;

    database.migrate_to_current().await?;

    let pool = database.pool();
    let mut expected_refresh_rates: Vec<Option<Fields>> = REFRESH_RATES.iter().map(|(_, fields)| *fields).collect();
    expected_refresh_rates.push(None);
    let mut expected_cache_durations = vec![None; REFRESH_RATES.len()];
    expected_cache_durations.push(Some(Fields::new(0, 0, 25_200_000_000)));
    assert_eq!(
        fields(&read_intervals(pool, "context_source_registrations", "refresh_rate_interval", "id").await?),
        expected_refresh_rates
    );
    assert_eq!(
        fields(&read_intervals(pool, "context_source_registrations", "management_cache_duration_interval", "id").await?),
        expected_cache_durations
    );
    assert_eq!(
        fields(&read_intervals(pool, "snapshots", "snapshot_lifetime_interval", "id").await?),
        vec![Some(Fields::new(0, 1, 50_400_000_000)), None]
    );
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release!(the_table_carries_across_as_its_fields);
