//! A near query reaches a source whose registration location was written as a JSON string as it reaches one written
//! as the object.

use andromeda_test_suite::{
    broker,
    cleanup::{Cleanup, Removal},
    context_source::ContextSource,
    geometry_strings::Written,
    identity_matcher::has_id,
    namespace::Namespace,
    registration_geometry_strings::{far_geometries, near_geometries, register_with_geometries},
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

/// Pins: Query Entities on broker A by type with `near;maxDistance==100000` around Madrid over four inclusive
/// registrations, two located over Madrid and two over Berlin, one of each pair writing its `location`,
/// `observationSpace` and `operationSpace` as geometry objects and the other as their clause 4.7.2 strings, each
/// source holding one Entity, answers the Entities of both Madrid sources and asks neither Berlin source
/// Clause: 4.7.2, 5.7.2.4, 5.10.2.4, 4.3.6.1, 4.10
#[gtest]
#[tokio::test]
async fn n_fed_qry_8011_a_near_query_reaches_a_source_located_by_a_json_string_as_by_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let madrid = far_geometries(&namespace)?;
    let berlin = near_geometries(&namespace)?;
    let mut cleanup = Cleanup::of(&broker);
    for (prefix, geometries, written) in [
        ("madrid-object", &madrid, Written::Object),
        ("madrid-text", &madrid, Written::Text),
        ("berlin-object", &berlin, Written::Object),
        ("berlin-text", &berlin, Written::Text),
    ] {
        let registration_id = namespace.registration_id(prefix)?;
        let registration = CSourceRegistration::builder(source.endpoint(prefix)?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::QueryEntity])
            .build()?;
        register_with_geometries(&broker, &registration, geometries, written).await?;
        // A forward to a registration left behind fails at its endpoint, and the cooldown that opens there holds back a
        // later test's registration naming the same endpoint.
        cleanup.remove(Removal::Registration(registration_id));
        let vehicle = Entity::output_builder()
            .id(namespace.urn("Vehicle", prefix)?)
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
        .geo_q(geoquery::near_max(100_000, Shape::Point(Position::try_new(-3.7, 40.4)?)))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(
        page.items(),
        unordered_elements_are![
            has_id(&namespace.urn("Vehicle", "madrid-object")?),
            has_id(&namespace.urn("Vehicle", "madrid-text")?)
        ]
    );
    let asked_berlin = source.received_matching(&SourceRequest::any_matching("/berlin-.*")).await?;
    expect_that!(asked_berlin, len(eq(0)));
    Ok(())
}
