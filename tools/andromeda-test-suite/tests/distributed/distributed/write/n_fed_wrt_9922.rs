//! A Context Source that can't be asked which Entities two patterns match is sent no purge.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    partial_outcome::PartialSuccess,
    report_matcher::batch_error,
    source_answer,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode};

/// Where the source gets its queries and its purges.
const ENTITIES: &str = "/ngsi-ld/v1/entities";

/// Pins: of an inclusive registration for the Vehicles of an `idPattern`, Purge Entities of Vehicles with another
/// `idPattern` answers 207 with one error under that registration, and its source gets no purge, when the source answers
/// the query for them with 503, and when the registration doesn't advertise a query, whose error is then a 422
/// Clause: 4.3.6.1, 5.6.21.4, 5.2.17
/// Recorded: a request has one `idPattern`, so the Entities both match are known only from the source itself. A purge
/// under one of the two would delete Entities the other leaves out
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9922_a_source_that_cannot_be_queried_is_sent_no_purge() -> Result<()> {
    for (operations, status, received) in [
        (
            vec![DistributedOperation::QueryEntity, DistributedOperation::PurgeEntity],
            StatusCode::BAD_GATEWAY,
            vec![Method::GET],
        ),
        (vec![DistributedOperation::PurgeEntity], StatusCode::UNPROCESSABLE_ENTITY, vec![]),
    ] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let source = ContextSource::start().await?;
        let vehicle_type = namespace.entity_type("Vehicle")?;
        source
            .answer(Method::GET, ENTITIES, source_answer::status(StatusCode::SERVICE_UNAVAILABLE))
            .await?;
        source.answer(Method::DELETE, ENTITIES, source_answer::status(StatusCode::NO_CONTENT)).await?;
        let registration_id = namespace.registration_id(1)?;
        let registration = CSourceRegistration::builder(source.root_endpoint()?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Bus")?)])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations(operations)
            .build()?;
        broker.registrations().register(&registration).send().await?;
        let _cleanup = Cleanup::of(&broker).registration(&registration_id);

        let report = broker
            .entities()
            .purge()
            .entity_type(&vehicle_type)
            .id_pattern(namespace.id_pattern("[A-Z][a-z]+")?)
            .send()
            .await?
            .partial()?;
        expect_that!(report.success, is_empty());
        expect_that!(report.errors, elements_are![batch_error().registration(&registration_id).status(status)]);
        let methods: Vec<Method> = source.received().await?.into_iter().map(|request| request.method).collect();
        expect_that!(methods, container_eq(received));
    }
    Ok(())
}
