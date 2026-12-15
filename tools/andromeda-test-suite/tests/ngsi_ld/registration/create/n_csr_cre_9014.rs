//! A registration ring closing on a negative zero is closed and stored.

use andromeda_test_suite::{
    broker,
    config::SuiteConfig,
    namespace::Namespace,
    negative_zero_ring::{closed_square, negative_zero_square},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::NgsiLdMediaType,
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: Create Context Source Registration with a `location` and an `operationSpace`, each the Polygon whose ring
/// opens on `[0,0]` and closes on `[-0,0.0]`, answers 201, and Retrieve Context Source Registration answers both as
/// the square from `[0,0]` to `[10,10]` whose ring of five positions ends on `[0,0]`
/// Clause: 4.7.1, 5.2.9, 5.9.2
/// Recorded: IETF RFC 7946 section 3.1.6 requires the first and last positions of a linear ring to contain identical
/// values and only recommends an identical representation; `-0` and `0` are one value, so the ring is closed
#[gtest]
#[tokio::test]
async fn n_csr_cre_9014_a_registration_ring_closing_on_a_negative_zero_is_closed_and_stored() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let registration_id = namespace.registration_id("negative-zero")?;
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(namespace.entity_type("RingSource")?)])
            .build()?])
        .location(negative_zero_square()?)
        .operation_space(negative_zero_square()?)
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    expect_that!(retrieved.location(), some(closed_square()));
    expect_that!(retrieved.operation_space(), some(closed_square()));
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
