//! A Snapshot clone written under the terms of its context is read as their expansion.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    core_context::core_entry,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, UncheckedDocument, headers::Accept, operation::CloneSnapshot},
    model::{Context, ContextEntry, Duration, ErrorType, InlineContext, KeyValuePair, NgsiLdMediaType, RawJson},
    snapshot::{QueryDocument, Snapshot, SnapshotClone, SnapshotId},
};
use serde_json::json;

/// How many `receiverInfo` pairs the clone carries, each holding its value under the term.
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

/// Pins: Clone Snapshot as application/ld+json under a body @context defining `life` as a plain term for
/// `snapshotLifetime` and `v` for `hasValue` typed `https://example.org/T`, with `life` written as `"PT2H"` and 300
/// `receiverInfo` pairs each writing their value under `v`, answers 201, and Retrieve Snapshot of the clone answers
/// `snapshotLifetime` PT2H and the 300 pairs with their values as written; under a body @context defining `prio` for
/// `snapshotPriority` typed `@json`, a clone writing `prio` as 9 answers 400 `BadRequestData` naming
/// `snapshotPriority`, and Retrieve Snapshot of that clone answers 404
/// Clause: 5.5.4, 5.5.7, 5.16.2.3, 5.16.2.4, Table 5.2.22-1, Table 5.2.41-1, JSON-LD 1.1 API section 5.1.2 (Expansion
/// Algorithm)
///
/// A plain term for a core term that defines nothing more is the core term. The datatype of `v` makes each value a
/// typed literal, whose string is the String `value` of a pair. A term typed `@json` reads the priority as one JSON
/// literal, which is no number.
#[gtest]
#[tokio::test]
async fn n_snp_cln_9900_a_clone_under_the_terms_of_its_context_is_read_as_their_expansion() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let source_id = format!("urn:ngsi-ld:Snapshot:{namespace}-source").parse::<SnapshotId>()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let source = Snapshot::builder()
        .id(source_id.clone())
        .query(QueryDocument::builder().entities([vehicle_type.as_str()]).build()?)
        .build()?;
    broker.snapshots().create(&source).send().await?;

    let terms = under(
        &broker,
        r#"{"life": "https://uri.etsi.org/ngsi-ld/snapshotLifetime", "v": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@type": "https://example.org/T"}}"#,
    )?;
    let clone_id = format!("urn:ngsi-ld:Snapshot:{namespace}-clone").parse::<SnapshotId>()?;
    let pairs = (0..PAIRS)
        .map(|index| KeyValuePair::new(format!("k{index}"), index.to_string()))
        .collect::<Vec<_>>();
    let clone = SnapshotClone::builder()
        .id(clone_id.clone())
        .lifetime("PT2H".parse()?)
        .receiver_info(pairs.iter().cloned())
        .build()?;
    // The clone model writes `snapshotLifetime` and each pair's `value` under their core terms only, so the lifetime
    // is renamed to its term and the pairs are written as text.
    let document = UncheckedDocument::try_from(clone.render())?
        .rename_member("snapshotLifetime", "life")
        .set_member("receiverInfo", &values_under_v(&pairs)?);
    let request = terms.unchecked(&CloneSnapshot { id: &source_id, clone: &clone })?.document(&document);
    expect_that!(&terms.send_unchecked(request).await, answered(StatusCode::CREATED));
    let cloned = reading.snapshots().retrieve(&clone_id).send().await?;
    expect_that!(cloned.lifetime(), some(eq(&"PT2H".parse::<Duration>()?)));
    expect_that!(cloned.receiver_info(), eq(pairs.as_slice()));

    let json_term = under(
        &broker,
        r#"{"prio": {"@id": "https://uri.etsi.org/ngsi-ld/snapshotPriority", "@type": "@json"}}"#,
    )?;
    let refused_id = format!("urn:ngsi-ld:Snapshot:{namespace}-refused").parse::<SnapshotId>()?;
    let prioritised = SnapshotClone::builder().id(refused_id.clone()).priority(9).build()?;
    // The clone model writes `snapshotPriority` under its core term only, so the member is renamed to the term.
    let document = UncheckedDocument::try_from(prioritised.render())?.rename_member("snapshotPriority", "prio");
    let request = json_term
        .unchecked(&CloneSnapshot {
            id: &source_id,
            clone: &prioritised,
        })?
        .document(&document);
    expect_that!(
        &json_term.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("'snapshotPriority'")
    );
    let unstored = reading.with_responses().snapshots().retrieve(&refused_id).send().await;
    expect_that!(&unstored, answered(StatusCode::NOT_FOUND));
    broker.snapshots().delete(&clone_id).send().await?;
    broker.snapshots().delete(&source_id).send().await?;
    Ok(())
}
