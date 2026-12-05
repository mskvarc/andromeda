//! A Snapshot member written under a term redefining its core term is read as its expansion.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    core_context::core_entry,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, UncheckedDocument, headers::Accept, operation::CreateSnapshot},
    model::{Context, ContextEntry, Duration, ErrorType, InlineContext, Input, NgsiLdMediaType, RawJson},
    snapshot::{QueryDocument, Snapshot, SnapshotId},
};

/// The broker, writing its bodies as application/ld+json under the inline @context `definition` and the Core
/// @context.
fn under(broker: &BrokerClient, definition: &str) -> Result<BrokerClient> {
    Ok(broker
        .with_context(Context::Multiple(vec![
            ContextEntry::Inline(definition.parse::<InlineContext>()?),
            core_entry()?,
        ]))?
        .with_context_delivery(ContextDelivery::LdJsonBody))
}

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
    let snapshot = |id: &SnapshotId| -> Result<Snapshot<Input>> {
        Ok(Snapshot::builder()
            .id(id.clone())
            .query(QueryDocument::builder().entities([vehicle_type.as_str()]).build()?)
            .build()?)
    };

    let indexed_id = format!("urn:ngsi-ld:Snapshot:{namespace}-indexed").parse::<SnapshotId>()?;
    let indexed = snapshot(&indexed_id)?;
    let index_term = under(
        &broker,
        r#"{"life": {"@id": "https://uri.etsi.org/ngsi-ld/snapshotLifetime", "@container": "@index"}}"#,
    )?;
    // The model writes `snapshotLifetime` under its core term only, so the member under the term is written as text.
    let lifetime: RawJson = r#"{"@none": "PT1H"}"#.parse()?;
    let document = UncheckedDocument::try_from(indexed.render())?.set_member("life", &lifetime);
    let request = index_term.unchecked(&CreateSnapshot { snapshot: &indexed })?.document(&document);
    expect_that!(&index_term.send_unchecked(request).await, answered(StatusCode::CREATED));
    let created = reading.snapshots().retrieve(&indexed_id).send().await?;
    expect_that!(created.lifetime(), some(eq(&"PT1H".parse::<Duration>()?)));
    broker.snapshots().delete(&indexed_id).send().await?;

    let literal_id = format!("urn:ngsi-ld:Snapshot:{namespace}-literal").parse::<SnapshotId>()?;
    let literal = snapshot(&literal_id)?;
    let json_term = under(
        &broker,
        r#"{"life": {"@id": "https://uri.etsi.org/ngsi-ld/snapshotLifetime", "@type": "@json"}}"#,
    )?;
    // The model writes `snapshotLifetime` under its core term only, so the member under the term is written as text.
    let lifetime: RawJson = r#""PT1H""#.parse()?;
    let document = UncheckedDocument::try_from(literal.render())?.set_member("life", &lifetime);
    let request = json_term.unchecked(&CreateSnapshot { snapshot: &literal })?.document(&document);
    expect_that!(
        &json_term.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("'snapshotLifetime'")
    );
    let unstored = reading.with_responses().snapshots().retrieve(&literal_id).send().await;
    expect_that!(&unstored, answered(StatusCode::NOT_FOUND));
    Ok(())
}
