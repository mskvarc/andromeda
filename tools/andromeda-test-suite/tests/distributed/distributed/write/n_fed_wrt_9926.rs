//! An Entity two registrations of one Context Source give up filtered Attributes of loses all of them by one purge, so a purge
//! that fails can be repeated.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    outcome::Done,
    partial_outcome::PartialSuccess,
    report_matcher::batch_error,
    source_answer::{self, problem_without_detail},
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{BatchEntityError, BatchOperationResult},
    model::{AttributeName, Entity, ErrorType},
    query::q,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};
use std::collections::BTreeSet;

/// Where the source gets its queries and its purges.
const ENTITIES: &str = "/ngsi-ld/v1/entities";

/// Pins: of a Context Source with two inclusive registrations, one for the speed of Vehicle 1 and one for the size of every
/// Vehicle, which holds the Vehicles 1 and 2 and answers the first purge of Vehicle 1 with 207 and an error for it, Purge
/// Entities with a `q` for both and `drop` of both answers 207 with one error for Vehicle 1 under each registration. The
/// same request again answers 204. Each time the source gets one purge for Vehicle 1, with `drop` of the speed and the
/// size, and one for Vehicle 2, with `drop` of the size alone
/// Clause: 5.6.21.4, 5.2.17
/// Recorded: clause 5.6.21.4 has "a partial success if some parts of purge Entities succeeded". Were the speed of Vehicle 1
/// deleted by itself, the repeated request wouldn't match it and would answer 204 with its size still there
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9926_a_purge_of_attributes_registered_apart_can_be_repeated_after_a_failure() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let ids = [namespace.urn("Vehicle", 1)?, namespace.urn("Vehicle", 2)?];
    let (speed, size) = ("speed".parse::<AttributeName>()?, "size".parse::<AttributeName>()?);
    let registration_ids = [namespace.registration_id(1)?, namespace.registration_id(2)?];
    let _cleanup = registration_ids.iter().fold(Cleanup::of(&broker), Cleanup::registration);
    let every = EntityInfo::new(vehicle_type.clone());
    for (registration_id, (vehicles, name)) in registration_ids.iter().zip([(every.clone().with_id(ids[0].clone()), &speed), (every, &size)]) {
        let registration = CSourceRegistration::builder(source.root_endpoint()?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities([vehicles]).property_names([name.clone()]).build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::QueryEntity, DistributedOperation::PurgeEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
    }
    let mut held = Vec::new();
    for id in &ids {
        let vehicle = Entity::output_builder().id(id.clone()).entity_type(vehicle_type.clone());
        held.push(vehicle.property(speed.clone(), 60).property(size.clone(), 5).build()?);
    }
    let query = || SourceRequest::new(Method::GET, ENTITIES);
    source.answer_when(query().query("id", &ids[0]), source_answer::entities(&held[..1])).await?;
    source.answer_when(query().without_query("id"), source_answer::entities(&held)).await?;
    let failed = BatchOperationResult {
        success: vec![],
        errors: vec![BatchEntityError {
            entity_id: ids[0].clone(),
            error: problem_without_detail(ErrorType::InternalError, "InternalError", Some(500)),
            registration_id: None,
        }],
    };
    let purge_of_the_first = SourceRequest::new(Method::DELETE, ENTITIES).query("id", &ids[0]);
    source.answer_once(&purge_of_the_first, source_answer::batch_result(&failed)).await?;
    source.answer(Method::DELETE, ENTITIES, source_answer::status(StatusCode::NO_CONTENT)).await?;

    let purge = async || {
        broker
            .entities()
            .purge()
            .entity_type(&vehicle_type)
            .q(q::attr(&speed).gt(5).and(q::attr(&size).gt(3)))
            .drop(vec![speed.clone(), size.clone()])
            .send()
            .await
    };
    let report = purge().await?.partial()?;
    expect_that!(report.success, is_empty());
    let of_the_first = |registration_id| {
        batch_error()
            .registration(registration_id)
            .entity(&ids[0])
            .status(StatusCode::INTERNAL_SERVER_ERROR)
    };
    expect_that!(
        report.errors,
        unordered_elements_are![of_the_first(&registration_ids[0]), of_the_first(&registration_ids[1])]
    );
    purge().await?.done()?;

    let received = source.received_on(Method::DELETE, ENTITIES).await?;
    let mut purged: Vec<(String, BTreeSet<String>)> = received
        .iter()
        .map(|request| {
            let named = |parameter: &str| {
                request
                    .url
                    .query_pairs()
                    .find(|(name, _)| name == parameter)
                    .map(|(_, value)| value.into_owned())
            };
            let dropped = named("drop").unwrap_or_default().split(',').map(str::to_owned).collect();
            (named("id").unwrap_or_default(), dropped)
        })
        .collect();
    purged.sort_unstable();
    let both = |id: &str| (id.to_owned(), BTreeSet::from(["size", "speed"].map(str::to_owned)));
    let size_alone = |id: &str| (id.to_owned(), BTreeSet::from(["size".to_owned()]));
    let [first, second] = [ids[0].as_str(), ids[1].as_str()];
    expect_that!(purged, container_eq([both(first), both(first), size_alone(second), size_alone(second)]));
    Ok(())
}
