//! A context source info user agent urn ngsi ld request copies the user agent of the triggering request, alone.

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
use http::{HeaderValue, Method, StatusCode, header::USER_AGENT};
use ngsi_ld::{
    http::{headers::Accept, operation::QueryEntities},
    model::Lossless,
    query::builders::SelectorTypeBuilder,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: Query Entities carrying `User-Agent: suite-client/1` over a registration whose `contextSourceInfo` maps
/// User-Agent to urn:ngsi-ld:request forwards the query with exactly one `User-Agent`, `suite-client/1`
/// Clause: 6.3.19, 4.3.6.5
/// Recorded: IETF RFC 9110 section 10.1.5 allows one `User-Agent` field, so the client's value replaces the broker's
/// own rather than joining it
#[gtest]
#[tokio::test]
async fn n_fed_qry_9401_a_context_source_info_user_agent_urn_ngsi_ld_request_copies_the_user_agent_of_the_triggering_request_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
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
    let request = broker
        .with_accept(Accept::any())
        .unchecked(&QueryEntities::builder().entity_type(&selector).format(Lossless::Normalized).build())?
        .append_header(USER_AGENT, HeaderValue::from_static("suite-client/1"));
    let answer = broker.send_unchecked(request).await;
    expect_that!(&answer, answered(StatusCode::OK));
    let forwarded = source.wait_for_on(Method::GET, "/a/ngsi-ld/v1/entities", 1).await?;
    expect_that!(forwarded, len(eq(1)));
    let received = forwarded.first().or_fail()?;
    let client = HeaderValue::from_static("suite-client/1");
    expect_that!(broker_user_agent::recorded(&received.headers), elements_are![eq(&client)]);
    Ok(())
}
