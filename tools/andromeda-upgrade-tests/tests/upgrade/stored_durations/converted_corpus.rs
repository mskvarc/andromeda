//! Every text of the corpus converts to the fields the conversion's rules
//! give it, in each of the three columns, and wherever the broker's reader
//! reads the same text it holds the same fields.

use crate::{
    fixtures::{
        registrations::{DurationRow, insert_duration_registrations, written_document},
        rehearsal::at,
        snapshot_records::insert_lifetime_records,
        statements::read_intervals,
        test_error::UpgradeTestError,
    },
    stored_durations::{
        corpus::stored_texts,
        oracle::{Fields, converted},
    },
};
use andromeda_ngsi_ld_lexicon::duration::Iso8601Duration;
use andromeda_upgrade_tests::release_schema::SealedRelease;
use sonic_rs::json;
use sqlx::postgres::types::PgInterval;

/// One text in this many also goes through `management.cacheDuration` and
/// `snapshotLifetime`.
const SAMPLE_STRIDE: usize = 100;

/// The most differing texts a failure lists.
const LISTED: usize = 20;

/// A text whose fields differ from the ones the rules give it.
struct Difference<'text> {
    /// The stored text.
    text: &'text str,
    /// The fields the rules give it.
    expected: Option<Fields>,
    /// The fields it was held as.
    actual: Option<Fields>,
}

impl Difference<'_> {
    /// The text and both of its conversions, on one line.
    fn line(&self) -> String {
        format!("{}: expected {:?}, held {:?}", self.text, self.expected, self.actual)
    }
}

/// Every text of `texts` whose stored fields in `actual`, in the same order,
/// differ from the fields of `expected`.
fn differences<'text>(texts: &[&'text str], expected: &[Option<Fields>], actual: &[Option<PgInterval>]) -> Vec<Difference<'text>> {
    texts
        .iter()
        .zip(expected)
        .zip(actual)
        .filter_map(|((text, expected), actual)| {
            let actual = actual.as_ref().map(Fields::of_interval);
            (actual != *expected).then_some(Difference {
                text,
                expected: *expected,
                actual,
            })
        })
        .collect()
}

/// Asserts that `differences`, found among `checked` texts of `column`, is
/// empty, listing the first [`LISTED`].
fn assert_none_differ(column: &str, checked: usize, differences: &[Difference<'_>]) {
    let listed: Vec<String> = differences.iter().take(LISTED).map(Difference::line).collect();
    assert!(
        differences.is_empty(),
        "{} of {checked} texts of {column} differ; the first {}:\n{}",
        differences.len(),
        listed.len(),
        listed.join("\n")
    );
}

/// The identifier of the registration or Snapshot holding the corpus text at
/// `index`, ordered as the corpus is.
fn identifier(kind: &str, index: usize) -> String {
    format!("urn:ngsi-ld:{kind}:corpus-{index:07}")
}

#[tokio::test]
async fn every_text_of_the_corpus_converts_as_its_rules_give() -> Result<(), UpgradeTestError> {
    let texts = stored_texts();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let expected: Vec<Option<Fields>> = texts.iter().map(|text| converted(text)).collect();
    let read_otherwise: Vec<Difference<'_>> = texts
        .iter()
        .zip(&expected)
        .filter_map(|(text, expected)| {
            let read = text.parse::<Iso8601Duration>().ok().map(Fields::of_duration)?;
            (read != *expected).then_some(Difference {
                text,
                expected: *expected,
                actual: read,
            })
        })
        .collect();
    assert_none_differ("the broker's reader", texts.len(), &read_otherwise);

    let (mut database, _) = at(SealedRelease::V1_1_1).await?;
    let properties = written_document(&json!({
        "id": identifier("ContextSourceRegistration", 0),
        "type": "ContextSourceRegistration",
        "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
        "endpoint": "https://source.example.com/",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-02T00:00:00Z"
    }))?;
    let rows: Vec<DurationRow> = texts
        .iter()
        .enumerate()
        .map(|(index, text)| DurationRow {
            id: identifier("ContextSourceRegistration", index),
            refresh_rate: Some((*text).to_owned()),
            cache_duration: (index % SAMPLE_STRIDE == 0).then(|| (*text).to_owned()),
        })
        .collect();
    insert_duration_registrations(database.pool(), &properties, &rows).await?;
    let records: Vec<(String, Option<String>)> = texts
        .iter()
        .enumerate()
        .step_by(SAMPLE_STRIDE)
        .map(|(index, text)| (identifier("Snapshot", index), Some((*text).to_owned())))
        .collect();
    insert_lifetime_records(database.pool(), &records).await?;

    database.migrate_to_current().await?;

    let pool = database.pool();
    let refresh_rates = read_intervals(pool, "context_source_registrations", "refresh_rate_interval", "id").await?;
    assert_none_differ("refresh_rate", texts.len(), &differences(&texts, &expected, &refresh_rates));
    let sampled_texts: Vec<&str> = texts.iter().copied().step_by(SAMPLE_STRIDE).collect();
    let sampled_expected: Vec<Option<Fields>> = expected.iter().copied().step_by(SAMPLE_STRIDE).collect();
    let cache_durations: Vec<Option<PgInterval>> = read_intervals(pool, "context_source_registrations", "management_cache_duration_interval", "id")
        .await?
        .into_iter()
        .step_by(SAMPLE_STRIDE)
        .collect();
    assert_none_differ(
        "management_cache_duration",
        sampled_texts.len(),
        &differences(&sampled_texts, &sampled_expected, &cache_durations),
    );
    let lifetimes = read_intervals(pool, "snapshots", "snapshot_lifetime_interval", "id").await?;
    assert_none_differ(
        "snapshot_lifetime",
        sampled_texts.len(),
        &differences(&sampled_texts, &sampled_expected, &lifetimes),
    );
    database.drop_database().await?;
    Ok(())
}
