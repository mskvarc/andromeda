//! A retrieval reaches a registration created in a tenant that held none, and not once it is deleted.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    context_source::ContextSource,
    entity_matcher::{has_attribute, lacks_attribute},
    namespace::Namespace,
    outcome::Done,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::Entity,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: in a tenant holding no registration, Retrieve Entity of a Vehicle held locally with `brandName` answers it
/// and contacts no source; once an inclusive registration of the Vehicle's speed advertising `retrieveEntity` is
/// created, the next retrieval answers `brandName` and the speed its source holds; once the registration is deleted,
/// the next one answers `brandName` alone and contacts no source
/// Clause: 5.7.1.4, 5.9.2, 5.9.5, 5.12
/// Tenant: private (it needs a tenant that holds no registration, and the default tenant holds the registrations of
/// other tests)
#[gtest]
#[tokio::test]
async fn n_fed_ret_5001_a_retrieval_reaches_a_registration_created_in_a_tenant_that_held_none_and_not_once_it_is_deleted() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let source = ContextSource::start().await?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let registration_id = namespace.registration_id(1)?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("brandName", "Mercedes")
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let source_entity = Entity::output_builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 56)
        .build()?;
    let forwarded_request = SourceRequest::matching(Method::GET, "/s1/ngsi-ld/v1/entities/[^/]+");
    source.answer_when(forwarded_request.clone(), source_answer::entity(&source_entity)).await?;
    let before = broker.with_accept(Accept::any()).entities().retrieve(&vehicle_id).send().await?;
    expect_that!(
        before.body(),
        all!(has_attribute("brandName", any_attribute().value("Mercedes")), lacks_attribute("speed"))
    );
    expect_that!(source.received_matching(&forwarded_request).await?, len(eq(0)));
    let registration = CSourceRegistration::builder(source.endpoint("s1")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id(vehicle_id.clone())])
            .property_names(["speed"])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let registered = broker.with_accept(Accept::any()).entities().retrieve(&vehicle_id).send().await?;
    expect_that!(
        registered.body(),
        all!(
            has_attribute("brandName", any_attribute().value("Mercedes")),
            has_attribute("speed", any_attribute().value(56))
        )
    );
    expect_that!(source.received_matching(&forwarded_request).await?, len(eq(1)));
    broker.registrations().delete(&registration_id).send().await?;
    let after = broker.with_accept(Accept::any()).entities().retrieve(&vehicle_id).send().await?;
    expect_that!(
        after.body(),
        all!(has_attribute("brandName", any_attribute().value("Mercedes")), lacks_attribute("speed"))
    );
    expect_that!(source.received_matching(&forwarded_request).await?, len(eq(1)));
    Ok(())
}
