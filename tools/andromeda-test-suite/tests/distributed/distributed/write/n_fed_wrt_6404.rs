//! Property members newer than the source version are removed.

use andromeda_test_suite::{
    body_pattern::BodyPattern,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    outcome::Done,
    problem::answered,
    source_answer,
    source_request::SourceRequest,
};
use cefact_units::UnitCode;
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{UncheckedDocument, operation::RegisterContextSource},
    model::{Entity, Property, RawJson},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: Create Entity with a Property carrying `datasetId`, `expiresAt`, `observedAt`, `unitCode` and `valueType`,
/// under an inclusive registration declaring `ngsildConformance` 1.0, is forwarded once with value and none of
/// those members
/// Clause: 4.3.6.8, 4.3.6.6
#[gtest]
#[tokio::test]
async fn n_fed_wrt_6404_property_members_newer_than_the_source_version_are_removed() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let registration_id = namespace.registration_id(1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::CreateEntity])
        .build()?;
    // The model refuses it (a registration contextSourceInfo), so `contextSourceInfo` is written as text.
    let context_source_info: RawJson = r#"[{"key": "ngsildConformance", "value": "1.0"}]"#.parse()?;
    let document = UncheckedDocument::try_from(registration.render())?.set_member("contextSourceInfo", &context_source_info);
    let request = broker
        .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
        .document(&document);
    let answer = broker.send_unchecked(request).await;
    expect_that!(&answer, answered(StatusCode::CREATED));
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    source
        .answer(Method::POST, "/ngsi-ld/v1/entities", source_answer::status(StatusCode::CREATED))
        .await?;
    let vehicle = Entity::builder()
        .id(vehicle_id)
        .entity_type(vehicle_type.clone())
        .property(
            "speed",
            Property::builder(10)
                .unit_code(UnitCode::Kmh)
                .value_type("http://www.w3.org/2001/XMLSchema#integer".parse()?)
                .dataset_id(namespace.dataset_id("Dataset", 1)?)
                .observed_at("2020-01-01T00:00:00Z".parse()?)
                .expires_at("2099-01-01T00:00:00Z".parse()?),
        )
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let forwarded_request = SourceRequest::new(Method::POST, "/ngsi-ld/v1/entities")
        .body(BodyPattern::Selects(format!("$[?(@.id == 'urn:ngsi-ld:Vehicle:{namespace}-1')]").parse()?));
    let forwarded = source.received_matching(&forwarded_request).await?;
    expect_that!(forwarded, len(eq(1)));
    let forwarded_request_2 = SourceRequest::new(Method::POST, "/ngsi-ld/v1/entities")
        .body(BodyPattern::Selects(format!("$[?(@.id == 'urn:ngsi-ld:Vehicle:{namespace}-1')]").parse()?))
        .body(BodyPattern::Selects("$.speed.value".parse()?));
    let forwarded_2 = source.received_matching(&forwarded_request_2).await?;
    expect_that!(forwarded_2, len(eq(1)));
    let forwarded_request_3 = SourceRequest::new(Method::POST, "/ngsi-ld/v1/entities")
        .body(BodyPattern::Selects(format!("$[?(@.id == 'urn:ngsi-ld:Vehicle:{namespace}-1')]").parse()?))
        .body(BodyPattern::Selects("$.speed.datasetId".parse()?));
    let forwarded_3 = source.received_matching(&forwarded_request_3).await?;
    expect_that!(forwarded_3, len(eq(0)));
    let forwarded_request_4 = SourceRequest::new(Method::POST, "/ngsi-ld/v1/entities")
        .body(BodyPattern::Selects(format!("$[?(@.id == 'urn:ngsi-ld:Vehicle:{namespace}-1')]").parse()?))
        .body(BodyPattern::Selects("$.speed.expiresAt".parse()?));
    let forwarded_4 = source.received_matching(&forwarded_request_4).await?;
    expect_that!(forwarded_4, len(eq(0)));
    let forwarded_request_5 = SourceRequest::new(Method::POST, "/ngsi-ld/v1/entities")
        .body(BodyPattern::Selects(format!("$[?(@.id == 'urn:ngsi-ld:Vehicle:{namespace}-1')]").parse()?))
        .body(BodyPattern::Selects("$.speed.observedAt".parse()?));
    let forwarded_5 = source.received_matching(&forwarded_request_5).await?;
    expect_that!(forwarded_5, len(eq(0)));
    let forwarded_request_6 = SourceRequest::new(Method::POST, "/ngsi-ld/v1/entities")
        .body(BodyPattern::Selects(format!("$[?(@.id == 'urn:ngsi-ld:Vehicle:{namespace}-1')]").parse()?))
        .body(BodyPattern::Selects("$.speed.unitCode".parse()?));
    let forwarded_6 = source.received_matching(&forwarded_request_6).await?;
    expect_that!(forwarded_6, len(eq(0)));
    let forwarded_request_7 = SourceRequest::new(Method::POST, "/ngsi-ld/v1/entities")
        .body(BodyPattern::Selects(format!("$[?(@.id == 'urn:ngsi-ld:Vehicle:{namespace}-1')]").parse()?))
        .body(BodyPattern::Selects("$.speed.valueType".parse()?));
    let forwarded_7 = source.received_matching(&forwarded_request_7).await?;
    expect_that!(forwarded_7, len(eq(0)));
    Ok(())
}
