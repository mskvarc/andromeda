//! A capture asked for one language stores every language of the Entity a peer answers.

use andromeda_test_suite::{
    attribute_matcher::attribute_of,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::has_attribute,
    namespace::Namespace,
    nth::nth,
    outcome::Done,
    peer_role::PeerRole,
    snapshot_capture::await_status,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{AttributeKind, Entity, NgsiLdMediaType},
    query::language_filter::LanguageFilter,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
    snapshot::{QueryDocument, SettledStatus, Snapshot, SnapshotId, SnapshotStatus},
};

/// Pins: a Snapshot on broker A of a query with lang=nl over a type broker B holds a Sign of, labelled north in English and
/// noord in Dutch, answers the label under it as the `LanguageProperty` with both texts
/// Clause: 5.16.1.4, 5.7.2.5, 4.15
/// Recorded: a language filter converts the Attributes an operation returns, and a Snapshot holds the Entities its queries
/// select
#[gtest]
#[tokio::test]
async fn n_snp_cre_7561_a_capture_asked_for_one_language_stores_every_language_a_peer_answers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sign_type = namespace.entity_type("Sign")?;
    let sign = Entity::builder()
        .id(namespace.urn("Sign", 1)?)
        .entity_type(sign_type.clone())
        .language_property("label", [("en", "north"), ("nl", "noord")])
        .build()?;
    broker::client(BrokerRole::B)?.entities().create(&sign).send().await?.done()?;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(sign_type.clone()).with_id_pattern(namespace.id_pattern("Sign")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let in_dutch = QueryDocument::builder()
        .entities([sign_type.as_str()])
        .lang("nl".parse::<LanguageFilter>()?)
        .build()?;
    let snapshot = Snapshot::builder().id(snapshot_id.clone()).query(in_dutch).build()?;
    broker.snapshots().create(&snapshot).send().await?;
    await_status(&broker, &snapshot_id, SnapshotStatus::Settled(SettledStatus::Success)).await?;
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .on_snapshot(&snapshot_id)
        .entities()
        .query()
        .entity_type(&sign_type)
        .send()
        .await?;
    let both = attribute_of(AttributeKind::LanguageProperty).language("en", "north").language("nl", "noord");
    expect_that!(page.items(), len(eq(1)));
    expect_that!(page.items(), nth(0, has_attribute("label", both)));
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
