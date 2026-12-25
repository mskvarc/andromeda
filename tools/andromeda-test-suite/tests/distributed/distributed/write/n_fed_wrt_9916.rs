//! A purge that failed at a Context Source in part can be repeated until everything is deleted there.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    outcome::Done,
    partial_outcome::PartialSuccess,
    report_matcher::batch_error,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::AttributeName,
    query::q,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Where the source gets its purges.
const ENTITIES: &str = "/ngsi-ld/v1/entities";

/// Pins: of a Context Source with two registrations, one for the speed and one for the brand of Vehicles, which answers the
/// first purge of the brand with 503, Purge Entities with a q for a speed above 5 and `drop` speed and brand answers 207
/// with an error for each registration, and the source is not asked to delete the speed the q reads. The same request
/// again answers 204, and the source has then got the purge of the brand twice and that of the speed once, last
/// Clause: 5.6.21.4, 5.2.17
/// Recorded: clause 5.6.21.4 has "a partial success if some parts of purge Entities succeeded". With the speed deleted, the
/// Vehicle would match the q no more, and the repeated request would answer 204 with the brand still there
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9916_a_purge_failed_in_part_can_be_repeated() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let (speed, brand) = ("speed".parse::<AttributeName>()?, "brand".parse::<AttributeName>()?);
    let registration_ids = [namespace.registration_id(1)?, namespace.registration_id(2)?];
    let _cleanup = registration_ids.iter().fold(Cleanup::of(&broker), Cleanup::registration);
    for (registration_id, name) in registration_ids.iter().zip([&speed, &brand]) {
        let registration = CSourceRegistration::builder(source.root_endpoint()?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(vehicle_type.clone())])
                .property_names([name.clone()])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::PurgeEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
    }
    let purge_of = |name: &AttributeName| SourceRequest::new(Method::DELETE, ENTITIES).query("drop", name);
    source
        .answer_once(&purge_of(&brand), source_answer::status(StatusCode::SERVICE_UNAVAILABLE))
        .await?;
    source.answer(Method::DELETE, ENTITIES, source_answer::status(StatusCode::NO_CONTENT)).await?;

    let purge = async || {
        broker
            .entities()
            .purge()
            .entity_type(&vehicle_type)
            .q(q::attr(&speed).gt(5))
            .drop(vec![speed.clone(), brand.clone()])
            .send()
            .await
    };
    let report = purge().await?.partial()?;
    expect_that!(
        report.errors,
        unordered_elements_are![
            batch_error().registration(&registration_ids[0]),
            batch_error().registration(&registration_ids[1])
        ]
    );
    expect_that!(source.received_matching(&purge_of(&speed)).await?, is_empty());

    purge().await?.done()?;
    let received = source.received_on(Method::DELETE, ENTITIES).await?;
    let dropped: Vec<String> = received
        .iter()
        .filter_map(|request| request.url.query_pairs().find(|(name, _)| name == "drop").map(|(_, value)| value.into_owned()))
        .collect();
    expect_that!(dropped, container_eq(["brand", "brand", "speed"].map(str::to_owned)));
    Ok(())
}
