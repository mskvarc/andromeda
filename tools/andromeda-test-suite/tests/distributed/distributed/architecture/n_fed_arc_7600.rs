//! A domain serving only the Core API answers a federated query and retrieve through operations of the API alone.

use andromeda_test_suite::{
    api_resource::an_api_operation,
    attribute_matcher::any_attribute,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    entity_matcher::has_attribute,
    identity_matcher::has_id,
    namespace::Namespace,
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::Entity,
    registration::{CSourceRegistration, EntityInfo, OperationGroup, RegistrationInfo, RegistrationMode},
};

/// Pins: Query Entities by type and Retrieve Entity on broker A, under an inclusive registration advertising
/// `federationOps` whose endpoint is a domain answering only Query Entities and Retrieve Entity, answer the domain's
/// Vehicle, and every request the domain receives is a method Table 6.2-1 defines on a resource below its API root
/// Clause: 4.3.1, 4.3.4, 6.2, 5.7.1.4, 5.7.2.4, 4.20
#[gtest]
#[tokio::test]
async fn n_fed_arc_7600_a_domain_serving_only_the_core_api_answers_a_federated_query_and_retrieve_through_operations_of_the_api_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let domain = ContextSource::start().await?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let registration_id = namespace.registration_id(1)?;
    let vehicle = Entity::output_builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 10)
        .build()?;
    domain
        .answer(Method::GET, &format!("/ngsi-ld/v1/entities/{vehicle_id}"), source_answer::entity(&vehicle))
        .await?;
    domain.answer(Method::GET, "/ngsi-ld/v1/entities", source_answer::entities(&[vehicle])).await?;
    let registration = CSourceRegistration::builder(domain.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([OperationGroup::FederationOps])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let page = broker.with_accept(Accept::any()).entities().query().entity_type(&vehicle_type).send().await?;
    expect_that!(page.items(), elements_are![has_id(&vehicle_id)]);
    let retrieved = broker.with_accept(Accept::any()).entities().retrieve(&vehicle_id).send().await?;
    expect_that!(retrieved.body(), has_attribute("speed", any_attribute().value(10)));
    let journal = domain.journal().await?;
    expect_that!(journal, not(is_empty()));
    expect_that!(journal, each(an_api_operation()));
    Ok(())
}
