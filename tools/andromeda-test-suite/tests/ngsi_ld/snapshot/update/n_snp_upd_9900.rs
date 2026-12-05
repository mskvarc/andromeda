//! A Snapshot Fragment written under the terms of its context is read as their expansion.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    core_context::core_entry,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, UncheckedDocument, headers::Accept, operation::UpdateSnapshot},
    model::{Context, ContextEntry, Duration, ErrorType, InlineContext, KeyValuePair, NgsiLdMediaType, RawJson},
    snapshot::{QueryDocument, Snapshot, SnapshotFragment, SnapshotId, SnapshotPriority},
};
use serde_json::json;

/// How many `receiverInfo` pairs the fragment carries, each holding its value under the term.
const PAIRS: usize = 300;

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

/// `pairs` written with each value under the term `v`.
fn values_under_v(pairs: &[KeyValuePair]) -> Result<RawJson> {
    let written = pairs.iter().map(|pair| json!({"key": pair.key(), "v": pair.value()})).collect::<Vec<_>>();
    Ok(serde_json::to_string(&written)?.parse()?)
}

/// Pins: Update Snapshot Status as application/ld+json under a body @context defining `life` as a plain term for
/// `snapshotLifetime`, with `life` written as `"PT2H"`, answers 200 and Retrieve Snapshot answers `snapshotLifetime`
/// PT2H; under a body @context defining `v` for `hasValue` typed `https://example.org/T`, a fragment whose 300
/// `receiverInfo` pairs each write their value under `v` answers 200 and Retrieve Snapshot answers the 300 pairs with
/// their values as written; under a body @context defining `prio` for `snapshotPriority` typed `@json`, a fragment
/// writing `prio` as 9 answers 400 `BadRequestData` naming `snapshotPriority`, and the priority stays 5
/// Clause: 5.5.4, 5.5.7, 5.16.4.4, Table 5.2.22-1, Table 5.2.41-1, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm)
///
/// A plain term for a core term that defines nothing more is the core term. The datatype of `v` makes each value a
/// typed literal, whose string is the String `value` of a pair. A term typed `@json` reads the priority as one JSON
/// literal, which is no number.
#[gtest]
#[tokio::test]
async fn n_snp_upd_9900_a_fragment_under_the_terms_of_its_context_is_read_as_their_expansion() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .query(QueryDocument::builder().entities([vehicle_type.as_str()]).build()?)
        .build()?;
    broker.snapshots().create(&snapshot).send().await?;

    let plain_term = under(&broker, r#"{"life": "https://uri.etsi.org/ngsi-ld/snapshotLifetime"}"#)?;
    let longer = SnapshotFragment::builder().lifetime("PT2H".parse()?).build()?;
    // The fragment model writes `snapshotLifetime` under its core term only, so the member is renamed to the term.
    let document = UncheckedDocument::try_from(longer.render())?.rename_member("snapshotLifetime", "life");
    let request = plain_term
        .unchecked(&UpdateSnapshot {
            id: &snapshot_id,
            fragment: &longer,
        })?
        .document(&document);
    expect_that!(&plain_term.send_unchecked(request).await, answered(StatusCode::OK));
    let lengthened = reading.snapshots().retrieve(&snapshot_id).send().await?;
    expect_that!(lengthened.lifetime(), some(eq(&"PT2H".parse::<Duration>()?)));

    let typed_term = under(
        &broker,
        r#"{"v": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@type": "https://example.org/T"}}"#,
    )?;
    let pairs = (0..PAIRS)
        .map(|index| KeyValuePair::new(format!("k{index}"), index.to_string()))
        .collect::<Vec<_>>();
    let informed = SnapshotFragment::builder().receiver_info(pairs.iter().cloned()).build()?;
    // The model writes each pair's `value` under its core term only, so the pairs are written as text.
    let document = UncheckedDocument::try_from(informed.render())?.set_member("receiverInfo", &values_under_v(&pairs)?);
    let request = typed_term
        .unchecked(&UpdateSnapshot {
            id: &snapshot_id,
            fragment: &informed,
        })?
        .document(&document);
    expect_that!(&typed_term.send_unchecked(request).await, answered(StatusCode::OK));
    let informed_snapshot = reading.snapshots().retrieve(&snapshot_id).send().await?;
    expect_that!(informed_snapshot.receiver_info(), eq(pairs.as_slice()));

    let json_term = under(
        &broker,
        r#"{"prio": {"@id": "https://uri.etsi.org/ngsi-ld/snapshotPriority", "@type": "@json"}}"#,
    )?;
    let raised = SnapshotFragment::builder().priority(9).build()?;
    // The fragment model writes `snapshotPriority` under its core term only, so the member is renamed to the term.
    let document = UncheckedDocument::try_from(raised.render())?.rename_member("snapshotPriority", "prio");
    let request = json_term
        .unchecked(&UpdateSnapshot {
            id: &snapshot_id,
            fragment: &raised,
        })?
        .document(&document);
    expect_that!(
        &json_term.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("'snapshotPriority'")
    );
    let unraised = reading.snapshots().retrieve(&snapshot_id).send().await?;
    expect_that!(unraised.priority(), some(eq(SnapshotPriority::try_new(5)?)));
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
