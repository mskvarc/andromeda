//! What a Context Source reports of a purge it completed in part is part of the answer.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    partial_outcome::PartialSuccess,
    report_matcher::batch_error,
    source_answer::{self, problem_without_detail},
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::{
    http::{BatchEntityError, BatchOperationResult},
    model::{EntityId, ErrorType},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Where the source gets its purges.
const ENTITIES: &str = "/ngsi-ld/v1/entities";

/// Pins: Purge Entities by type matching an inclusive registration whose source answers 207 with Vehicle 1 in its
/// success and Vehicle 2 in its errors, under a registration of its own, answers 207 with Vehicle 1 in success and one
/// error, for Vehicle 2 under the registration of this broker, and with one error under that registration when the 207
/// of the source has no body or one that is no `BatchOperationResult`
/// Clause: 5.6.21.4, 5.2.16, 5.2.17
/// Recorded: clause 5.6.21.4 has "a partial success if some parts of purge Entities succeeded"
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9918_what_a_source_reports_of_a_partial_purge_is_part_of_the_answer() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let [purged_id, left_id] = [namespace.urn("Vehicle", 1)?, namespace.urn("Vehicle", 2)?];
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(vehicle_type.clone())]).build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::PurgeEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);
    let partial = BatchOperationResult {
        success: vec![purged_id.clone()],
        errors: vec![BatchEntityError {
            entity_id: left_id.clone(),
            error: problem_without_detail(ErrorType::InternalError, "InternalError", Some(500)),
            registration_id: Some(namespace.registration_id(7)?),
        }],
    };
    // Table 5.2.17-1 needs an entity for every error, and the registration stands for one where none is known.
    let unknown_entity: EntityId = registration_id.to_string().parse()?;
    let json = HeaderValue::from_static("application/json");
    let unread = || {
        batch_error()
            .registration(&registration_id)
            .entity(&unknown_entity)
            .status(StatusCode::BAD_GATEWAY)
    };
    for (answer, success, error) in [
        (
            source_answer::batch_result(&partial),
            vec![purged_id],
            batch_error()
                .registration(&registration_id)
                .entity(&left_id)
                .status(StatusCode::INTERNAL_SERVER_ERROR),
        ),
        (source_answer::status(StatusCode::MULTI_STATUS), vec![], unread()),
        (source_answer::text(StatusCode::MULTI_STATUS, json, r#"{"purged":1}"#), vec![], unread()),
    ] {
        source.answer_once(&SourceRequest::new(Method::DELETE, ENTITIES), answer).await?;
        let report = broker.entities().purge().entity_type(&vehicle_type).send().await?.partial()?;
        expect_that!(report.success, container_eq(success));
        expect_that!(report.errors, elements_are![error]);
    }
    Ok(())
}
