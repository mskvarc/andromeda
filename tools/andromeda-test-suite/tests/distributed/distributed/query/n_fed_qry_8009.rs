//! A near query reaches the sources whose area may hold a match and those declaring no area.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    identity_matcher::has_id,
    namespace::Namespace,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        geometry::{Position, Shape},
    },
    query::geoquery,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: Query Entities on broker A by type with `near;maxDistance==100000` around Madrid over inclusive
/// registrations located at Madrid, located at Berlin and located nowhere, each source holding one Entity, answers
/// the Entities of the Madrid source and of the registration without a location, and asks the Berlin source never
/// Clause: 5.7.2.4, 5.10.2.4, 4.3.6.1, 4.10
/// Recorded: clause 5.10.2.4 matches the geoquery against the registration location "if the location directly
/// matches or if the location possibly contains locations that would match the geoquery", and a registration that
/// declares no location constrains none, so it may serve any area
#[gtest]
#[tokio::test]
async fn n_fed_qry_8009_a_near_query_reaches_the_sources_whose_area_may_hold_a_match_and_those_declaring_none() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let madrid = Shape::Point(Position::try_new(-3.7, 40.4)?);
    let berlin = Shape::Point(Position::try_new(13.4, 52.5)?);
    let registration_madrid_id = namespace.registration_id("madrid")?;
    let registration_berlin_id = namespace.registration_id("berlin")?;
    let registration_anywhere_id = namespace.registration_id("anywhere")?;
    let mut registrations = Vec::new();
    for (id, prefix, location) in [
        (&registration_madrid_id, "madrid", Some(madrid.clone())),
        (&registration_berlin_id, "berlin", Some(berlin)),
        (&registration_anywhere_id, "anywhere", None),
    ] {
        let builder = CSourceRegistration::builder(source.endpoint(prefix)?)
            .id(id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::QueryEntity]);
        registrations.push(match location {
            Some(location) => builder.location(location).build()?,
            None => builder.build()?,
        });
    }
    for registration in &registrations {
        broker.registrations().register(registration).send().await?;
    }
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registrations_cleanup = Cleanup::of(&broker)
        .registration(&registration_madrid_id)
        .registration(&registration_berlin_id)
        .registration(&registration_anywhere_id);
    let vehicle_madrid_id = namespace.urn("Vehicle", "madrid")?;
    let vehicle_berlin_id = namespace.urn("Vehicle", "berlin")?;
    let vehicle_anywhere_id = namespace.urn("Vehicle", "anywhere")?;
    for (prefix, id) in [
        ("madrid", &vehicle_madrid_id),
        ("berlin", &vehicle_berlin_id),
        ("anywhere", &vehicle_anywhere_id),
    ] {
        let vehicle = Entity::output_builder()
            .id(id.clone())
            .entity_type(vehicle_type.clone())
            .property("speed", 1)
            .build()?;
        source
            .answer(Method::GET, &format!("/{prefix}/ngsi-ld/v1/entities"), source_answer::entities(&[vehicle]))
            .await?;
    }
    let page = broker
        .with_accept(Accept::any())
        .entities()
        .query()
        .geo_q(geoquery::near_max(100_000, madrid))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(page.items(), unordered_elements_are![has_id(&vehicle_madrid_id), has_id(&vehicle_anywhere_id)]);
    let asked_berlin = source.received_matching(&SourceRequest::any_matching("/berlin/.*")).await?;
    expect_that!(asked_berlin, len(eq(0)));
    Ok(())
}
