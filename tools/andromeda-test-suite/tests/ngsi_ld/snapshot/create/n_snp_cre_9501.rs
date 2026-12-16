//! A snapshot lifetime of any length past the configured maximum is given the maximum.

use andromeda_test_suite::{broker, namespace::Namespace, problem::answered};
use chrono::{TimeDelta, Utc};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateSnapshot},
    model::{NgsiLdMediaType, RawJson},
    snapshot::{QueryDocument, Snapshot, SnapshotId},
};

/// The front broker's `snapshot.max_lifetime`, the default.
const MAXIMUM_DAYS: i64 = 30;

/// Pins: Create Snapshot with a `snapshotLifetime` of P10000Y and of P300000Y each answers 201, and Retrieve Snapshot
/// answers an `expiresAt` thirty days after its creation, the front broker's maximum
/// Clause: 4.6.3, 5.16.1.4, Table 5.2.41-1
/// Recorded: Andromeda configuration, not v1.9.1: the front broker caps a Snapshot's lifetime at the default
/// `snapshot.max_lifetime` of thirty days; clause 5.16.1.4 sets `expiresAt` applying the configured limit and refuses
/// a lifetime only when it is not an ISO 8601 duration
#[gtest]
#[tokio::test]
async fn n_snp_cre_9501_a_snapshot_lifetime_of_any_length_past_the_maximum_is_given_the_maximum() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    for (n, lifetime) in [(1, "P10000Y"), (2, "P300000Y")] {
        let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-{n}").parse::<SnapshotId>()?;
        let snapshot = Snapshot::builder()
            .id(snapshot_id.clone())
            .query(QueryDocument::builder().entities([vehicle_type.as_str()]).build()?)
            .build()?;
        // The model holds no duration of 300000 years, so `snapshotLifetime` is written as text.
        let requested: RawJson = format!("\"{lifetime}\"").parse()?;
        let document = UncheckedDocument::try_from(snapshot.render())?.set_member("snapshotLifetime", &requested);
        let request = broker.unchecked(&CreateSnapshot { snapshot: &snapshot })?.document(&document);
        let sent = Utc::now();
        expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED), "{lifetime}");
        let replied = Utc::now();
        let retrieved = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .snapshots()
            .retrieve(&snapshot_id)
            .send()
            .await?;
        let expires_at = chrono::DateTime::<Utc>::from(*retrieved.expires_at());
        expect_that!(expires_at, ge(sent + TimeDelta::days(MAXIMUM_DAYS) - TimeDelta::seconds(1)), "{lifetime}");
        expect_that!(expires_at, le(replied + TimeDelta::days(MAXIMUM_DAYS) + TimeDelta::seconds(1)), "{lifetime}");
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
