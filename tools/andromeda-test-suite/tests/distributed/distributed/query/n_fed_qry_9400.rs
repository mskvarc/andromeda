//! A forwarded query reaches the context source under the broker's one user agent.

use andromeda_test_suite::{broker, broker_user_agent, cleanup::Cleanup, context_source::ContextSource, namespace::Namespace, source_answer};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: Query Entities over an inclusive registration forwards the query to the context source with exactly one
/// `User-Agent`, `andromeda/` and the release the broker reports
/// Clause: 6.3.19, 4.3.6.5
/// Recorded: IETF RFC 9110 section 10.1.5 says a user agent should send a `User-Agent` field; the broker names itself
/// with its release on every request it sends, forwarded ones included
#[gtest]
#[tokio::test]
async fn n_fed_qry_9400_a_forwarded_query_reaches_the_context_source_under_the_brokers_one_user_agent() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let expected = broker_user_agent::expected(&broker).await?;
    let registration_id = namespace.registration_id(1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let source_entities = [];
    source
        .answer(Method::GET, "/a/ngsi-ld/v1/entities", source_answer::entities(&source_entities))
        .await?;
    let registration = CSourceRegistration::builder(source.endpoint("a")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .property_names(["speed"])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    broker.with_accept(Accept::any()).entities().query().entity_type(&vehicle_type).send().await?;
    let forwarded = source.wait_for_on(Method::GET, "/a/ngsi-ld/v1/entities", 1).await?;
    expect_that!(forwarded, len(eq(1)));
    let request = forwarded.first().or_fail()?;
    expect_that!(broker_user_agent::recorded(&request.headers), elements_are![eq(&expected)]);
    Ok(())
}
