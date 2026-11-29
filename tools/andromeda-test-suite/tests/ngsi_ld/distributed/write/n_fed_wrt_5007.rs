//! A partial attribute update reaches a registration created in a tenant that held none, and not once it is deleted.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    context_source::ContextSource,
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{Attribute, AttributeName, Entity, NgsiLdMediaType, Property},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: in a tenant holding no registration, Partial Attribute Update of a Vehicle's speed answers 204 and contacts
/// no source; once an inclusive registration of the Vehicle's speed advertising `updateAttrs` is created, the next
/// update answers 204 and forwards its source one update; once the registration is deleted, the next one answers 204
/// and forwards nothing, and the Vehicle held locally has the last speed written
/// Clause: 5.6.4.4, 4.3.6.2, 5.9.2, 5.9.5, 5.12
/// Tenant: private (it needs a tenant that holds no registration, and the default tenant holds the registrations of
/// other tests)
#[gtest]
#[tokio::test]
async fn n_fed_wrt_5007_a_partial_update_reaches_a_registration_created_in_a_tenant_that_held_none_and_not_once_it_is_deleted() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let source = ContextSource::start().await?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let registration_id = namespace.registration_id(1)?;
    let speed: AttributeName = "speed".parse()?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 0)
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let forwarded_request = SourceRequest::matching(Method::PATCH, "/s1/ngsi-ld/v1/entities/[^/]+/attrs/speed");
    source
        .answer_when(forwarded_request.clone(), source_answer::status(StatusCode::NO_CONTENT))
        .await?;
    let update = |value: u32| -> Result<_> { Ok(Attribute::from(Property::builder(value).build()?).into_patch()) };
    broker.entities().update_attribute(&vehicle_id, &speed, update(1)?).send().await?.done()?;
    expect_that!(source.received_matching(&forwarded_request).await?, len(eq(0)));
    let registration = CSourceRegistration::builder(source.endpoint("s1")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id(vehicle_id.clone())])
            .property_names(["speed"])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::UpdateAttrs])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    broker.entities().update_attribute(&vehicle_id, &speed, update(2)?).send().await?.done()?;
    expect_that!(source.received_matching(&forwarded_request).await?, len(eq(1)));
    broker.registrations().delete(&registration_id).send().await?;
    broker.entities().update_attribute(&vehicle_id, &speed, update(3)?).send().await?.done()?;
    expect_that!(source.received_matching(&forwarded_request).await?, len(eq(1)));
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&vehicle_id)
        .locality(Locality::Local)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("speed", any_attribute().value(3)));
    Ok(())
}
