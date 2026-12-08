//! A context source info user agent urn ngsi ld request falls back to the broker's user agent when the client sent none.

use andromeda_test_suite::{
    broker,
    broker_user_agent,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    problem::answered,
    source_answer,
};
use googletest::prelude::*;
use http::{Method, StatusCode, header::USER_AGENT};
use ngsi_ld::{
    http::{headers::Accept, operation::QueryEntities},
    model::Lossless,
    query::builders::SelectorTypeBuilder,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: Query Entities carrying no `User-Agent` over a registration whose `contextSourceInfo` maps User-Agent to
/// urn:ngsi-ld:request forwards the query with exactly one `User-Agent`, `andromeda/` and the release the broker
/// reports
/// Clause: 6.3.19, 4.3.6.5
/// Recorded: there is no request value to copy, and IETF RFC 9110 section 10.1.5 says a user agent should send the
/// field, so the broker names itself
#[gtest]
#[tokio::test]
async fn n_fed_qry_9402_a_context_source_info_user_agent_urn_ngsi_ld_request_falls_back_to_the_brokers_user_agent_when_the_client_sent_none() -> Result<()> {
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
        .context_source_info(("User-Agent", "urn:ngsi-ld:request"))
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let selector = SelectorTypeBuilder::from(&vehicle_type).build()?;
    // The suite's HTTP client is built with no default `User-Agent`, so the request is the only place one could come from.
    let request = broker
        .with_accept(Accept::any())
        .unchecked(&QueryEntities::builder().entity_type(&selector).format(Lossless::Normalized).build())?;
    expect_that!(request.as_request().headers().get_all(USER_AGENT).iter().count(), eq(0));
    let answer = broker.send_unchecked(request).await;
    expect_that!(&answer, answered(StatusCode::OK));
    let forwarded = source.wait_for_on(Method::GET, "/a/ngsi-ld/v1/entities", 1).await?;
    expect_that!(forwarded, len(eq(1)));
    let received = forwarded.first().or_fail()?;
    expect_that!(broker_user_agent::recorded(&received.headers), elements_are![eq(&expected)]);
    Ok(())
}
