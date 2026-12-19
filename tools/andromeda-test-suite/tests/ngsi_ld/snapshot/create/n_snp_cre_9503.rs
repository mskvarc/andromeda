//! A snapshot lifetime outside ISO 8601 is refused.

use andromeda_test_suite::{broker, namespace::Namespace, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateSnapshot},
    model::{ErrorType, NgsiLdMediaType, RawJson},
    snapshot::{QueryDocument, Snapshot, SnapshotId},
};

/// Pins: Create Snapshot with a `snapshotLifetime` of P1.5DT2H, a fraction on an element other than the last, answers
/// 400 `BadRequestData`, and no snapshot exists
/// Clause: Table 5.2.41-1, 4.5.19.1, 5.16.1.4
#[gtest]
#[tokio::test]
async fn n_snp_cre_9503_a_snapshot_lifetime_outside_iso_8601_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .query(QueryDocument::builder().entities([vehicle_type.as_str()]).build()?)
        .build()?;
    // The model refuses it (a fraction before the last element), so `snapshotLifetime` is written as text.
    let lifetime: RawJson = r#""P1.5DT2H""#.parse()?;
    let document = UncheckedDocument::try_from(snapshot.render())?.set_member("snapshotLifetime", &lifetime);
    let request = broker.unchecked(&CreateSnapshot::builder().snapshot(&snapshot).build())?.document(&document);
    expect_that!(
        &broker.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData)
    );
    let retrieved = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .snapshots()
        .retrieve(&snapshot_id)
        .send()
        .await;
    expect_that!(&retrieved, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound));
    Ok(())
}
