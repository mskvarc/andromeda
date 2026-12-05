//! A Snapshot member written under a term redefining its core term is read as its expansion.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    problem::{answered, problem},
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{Duration, ErrorType, NgsiLdMediaType},
    snapshot::SnapshotId,
};

/// Pins: Create Snapshot as application/ld+json under a body @context defining `life` for `snapshotLifetime` with an
/// `@index` container, with `life` written as `{"@none": "PT1H"}`, answers 201, and Retrieve Snapshot answers
/// `snapshotLifetime` PT1H; under a body @context defining `life` for `snapshotLifetime` typed `@json`, Create Snapshot
/// with `life` written as `"PT1H"` answers 400 `BadRequestData` naming `snapshotLifetime`, and Retrieve Snapshot
/// answers 404
/// Clause: 5.5.7, 5.16.1.4, Table 5.2.41-1, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm)
///
/// An index map keyed `@none` holds its value with no index, so the lifetime under the `@index` term is the plain
/// string. A term typed `@json` reads the string as one JSON literal, which is no duration.
#[gtest]
#[tokio::test]
async fn n_snp_cre_9500_a_member_under_a_term_redefining_its_core_term_is_read_as_its_expansion() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));

    let indexed_id = format!("urn:ngsi-ld:Snapshot:{namespace}-indexed").parse::<SnapshotId>()?;
    // The snapshot model writes `snapshotLifetime` under its core term only, so the body is written as text.
    let indexed = format!(
        r#"{{"@context": {{"life": {{"@id": "https://uri.etsi.org/ngsi-ld/snapshotLifetime", "@container": "@index"}}}}, "id": "{indexed_id}", "type": "Snapshot", "snapshotQueries": [{{"type": "Query", "entities": [{{"type": "{vehicle_type}"}}]}}], "life": {{"@none": "PT1H"}}}}"#
    );
    let request = ld_json_request_to(&broker, Method::POST, "snapshots", &indexed)?;
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    let created = reading.snapshots().retrieve(&indexed_id).send().await?;
    expect_that!(created.lifetime(), some(eq(&"PT1H".parse::<Duration>()?)));
    broker.snapshots().delete(&indexed_id).send().await?;

    let literal_id = format!("urn:ngsi-ld:Snapshot:{namespace}-literal").parse::<SnapshotId>()?;
    // The snapshot model writes `snapshotLifetime` under its core term only, so the body is written as text.
    let literal = format!(
        r#"{{"@context": {{"life": {{"@id": "https://uri.etsi.org/ngsi-ld/snapshotLifetime", "@type": "@json"}}}}, "id": "{literal_id}", "type": "Snapshot", "snapshotQueries": [{{"type": "Query", "entities": [{{"type": "{vehicle_type}"}}]}}], "life": "PT1H"}}"#
    );
    let request = ld_json_request_to(&broker, Method::POST, "snapshots", &literal)?;
    expect_that!(
        &broker.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("'snapshotLifetime'")
    );
    let unstored = reading.with_responses().snapshots().retrieve(&literal_id).send().await;
    expect_that!(&unstored, answered(StatusCode::NOT_FOUND));
    Ok(())
}
