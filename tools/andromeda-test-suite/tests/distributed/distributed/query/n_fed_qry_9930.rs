//! A source answering more than the broker reads of one answer is left out with warning 111.

use andromeda_test_suite::{
    bounded_federation::register_peer,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    identity_matcher::has_id,
    namespace::Namespace,
    nth::nth,
    outcome::Done,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::{Accept, NgsiLdWarning, WarningCode},
    model::Entity,
    registration::RegistrationMode,
};

/// Pins: Query Entities on broker-f, which reads at most 64 KiB of one answer, over inclusive registrations of broker
/// B, whose Entity holds a string of 70 000 characters, and of broker C answers 200 with broker C's Entity only and
/// NGSILD-Warning code 111 naming the registration of broker B. Once broker B's Entity holds a short string, the same
/// query answers both without a warning
/// Clause: 6.3.17, 5.7.2.4
/// Recorded: clause 6.3.17 leaves what makes a payload unusable to the broker, and gives one 111
#[gtest]
#[tokio::test]
async fn n_fed_qry_9930_a_source_answering_more_than_is_read_of_one_answer_is_left_out_with_warning_111() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker_b = broker::client(BrokerRole::B)?;
    let broker_c = broker::client(BrokerRole::C)?;
    let bounded = broker::client(BrokerRole::F)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let large_id = namespace.urn("Vehicle", 1)?;
    let small_id = namespace.urn("Vehicle", 2)?;
    for (holder, id, note) in [(&broker_b, &large_id, "x".repeat(70_000)), (&broker_c, &small_id, "short".to_owned())] {
        let vehicle = Entity::builder()
            .id(id.clone())
            .entity_type(vehicle_type.clone())
            .property("note", note.as_str())
            .build()?;
        holder.entities().create(&vehicle).send().await?.done()?;
    }
    let large_source = register_peer(&bounded, &namespace, 1, PeerRole::B, RegistrationMode::Inclusive).await?;
    let small_source = register_peer(&bounded, &namespace, 2, PeerRole::C, RegistrationMode::Inclusive).await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&bounded).registration(&large_source).registration(&small_source);

    let page = bounded.with_accept(Accept::any()).entities().query().entity_type(&vehicle_type).send().await?;
    let warnings = page.warnings().valid().or_fail()?;
    let warned: Vec<&NgsiLdWarning> = warnings.iter().collect();
    verify_that!(warned, len(eq(1)))?;
    expect_that!(warned[0].code(), eq(WarningCode::RevalidationFailed));
    expect_that!(warned[0].text(), contains_substring(large_source.as_str()));
    expect_that!(page.items(), len(eq(1)));
    expect_that!(page.items(), nth(0, has_id(&small_id)));

    let shortened = Entity::builder()
        .id(large_id.clone())
        .entity_type(vehicle_type.clone())
        .property("note", "short")
        .build()?;
    broker_b.entities().replace(&shortened).send().await?;
    let page = bounded.with_accept(Accept::any()).entities().query().entity_type(&vehicle_type).send().await?;
    expect_that!(page.warnings().valid().is_none_or(|warnings| warnings.iter().next().is_none()), eq(true));
    expect_that!(page.items(), len(eq(2)));
    Ok(())
}
