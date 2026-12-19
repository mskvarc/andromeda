//! A snapshot lifetime with a decimal comma reads back normalized.

use andromeda_test_suite::{broker, namespace::Namespace, problem::answered};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateSnapshot},
    model::{NgsiLdMediaType, RawJson},
    snapshot::{QueryDocument, Snapshot, SnapshotId},
};

/// Pins: Create Snapshot with a `snapshotLifetime` of PT59,5M answers 201, and Retrieve Snapshot answers PT59M30S
/// Clause: Table 5.2.41-1, 4.5.19.1, 5.16.1.4
/// Recorded: Andromeda reading, not v1.9.1: a duration is written back from the months, days and microseconds it is
/// held as, so half a minute is thirty seconds; the clause sets no spelling for a duration the broker answers with
#[gtest]
#[tokio::test]
async fn n_snp_cre_9502_a_snapshot_lifetime_with_a_decimal_comma_reads_back_normalized() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .query(QueryDocument::builder().entities([vehicle_type.as_str()]).build()?)
        .build()?;
    // The model writes a decimal comma as a full stop, so `snapshotLifetime` is written as text.
    let lifetime: RawJson = r#""PT59,5M""#.parse()?;
    let document = UncheckedDocument::try_from(snapshot.render())?.set_member("snapshotLifetime", &lifetime);
    let request = broker.unchecked(&CreateSnapshot::builder().snapshot(&snapshot).build())?.document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .snapshots()
        .retrieve(&snapshot_id)
        .send()
        .await?;
    expect_that!(retrieved.lifetime().map(ToString::to_string), some(eq("PT59M30S")));
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
