//! A Context Source that can't be asked for the Entities two registrations of it share is sent no purge that would hide them.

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
use ngsi_ld::{
    model::{AttributeName, ErrorType},
    query::q,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Where the source gets its purges.
const ENTITIES: &str = "/ngsi-ld/v1/entities";

/// Pins: of a Context Source with two inclusive registrations, one for the speed of Vehicle 1 and one for the size of every
/// Vehicle, neither of which advertises a query, Purge Entities with a `q` for both and `drop` of both answers 207 with an
/// `OperationNotSupported` error under each registration, and the source gets no request
/// Clause: 5.6.21.4, 5.2.17
/// Recorded: which Vehicles both registrations give up something of is known from the source alone. Purged one after the
/// other, the first Attribute to go would hide the Vehicle from the second purge. Clause 5.6.8.4 has the same error where a
/// source lacks the operation that would complete another one
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9927_a_source_that_cannot_tell_the_entities_two_purges_share_is_sent_none() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    source.answer(Method::DELETE, ENTITIES, source_answer::status(StatusCode::NO_CONTENT)).await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let (speed, size) = ("speed".parse::<AttributeName>()?, "size".parse::<AttributeName>()?);
    let registration_ids = [namespace.registration_id(1)?, namespace.registration_id(2)?];
    let _cleanup = registration_ids.iter().fold(Cleanup::of(&broker), Cleanup::registration);
    let every = EntityInfo::new(vehicle_type.clone());
    let first = every.clone().with_id(namespace.urn("Vehicle", 1)?);
    for (registration_id, (vehicles, name)) in registration_ids.iter().zip([(first, &speed), (every, &size)]) {
        let registration = CSourceRegistration::builder(source.root_endpoint()?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities([vehicles]).property_names([name.clone()]).build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::PurgeEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
    }

    let report = broker
        .entities()
        .purge()
        .entity_type(&vehicle_type)
        .q(q::attr(&speed).gt(5).and(q::attr(&size).gt(3)))
        .drop(vec![speed, size])
        .send()
        .await?
        .partial()?;
    expect_that!(report.success, is_empty());
    let refused = |registration_id| batch_error().registration(registration_id).problem(ErrorType::OperationNotSupported);
    expect_that!(
        report.errors,
        unordered_elements_are![refused(&registration_ids[0]), refused(&registration_ids[1])]
    );
    expect_that!(source.received().await?, is_empty());
    Ok(())
}
