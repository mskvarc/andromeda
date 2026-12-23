//! Two entity queries of a Snapshot that retrieve two versions of one Attribute leave the more current one.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    captured_rooms::capture_current,
    cleanup::Cleanup,
    context_source::ContextSource,
    entity_matcher::has_attribute,
    namespace::Namespace,
    room_readings::Room,
    source_answer,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, Property},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
    snapshot::QueryDocument,
};
use wiremock::{
    Mock,
    matchers::{method, path},
};

/// Pins: a source answers the first entity query of a Snapshot with the temperature of 08:00 of a Room and the second
/// with that of 09:00, or the other way round. The Snapshot succeeds and holds the temperature of 09:00 either way
/// Clause: 5.16.1.4, 5.7.2.4, 4.5.5.3
#[gtest]
#[tokio::test]
async fn n_snp_cre_9541_the_more_current_of_two_versions_two_entity_queries_retrieved_is_stored() -> Result<()> {
    let broker = broker::front()?;
    for (label, hours) in [("the later last", [8, 9]), ("the later first", [9, 8])] {
        let namespace = Namespace::fresh();
        let source = ContextSource::start().await?;
        let room = Room::of(&namespace, 1)?;
        let answers = hours
            .into_iter()
            .map(|hour| {
                let version = Entity::output_builder()
                    .id(room.id.clone())
                    .entity_type(room.entity_type.clone())
                    .property(
                        "temperature",
                        Property::builder(hour).observed_at(format!("2026-11-06T0{hour}:00:00Z").parse()?),
                    )
                    .build()?;
                Ok(source_answer::entities(&[version]))
            })
            .collect::<Result<Vec<_>>>()?;
        source
            .answer_in_turn(|| Mock::given(method("GET")).and(path("/a/ngsi-ld/v1/entities")), answers)
            .await?;
        let registration_id = namespace.registration_id(1)?;
        let registration = CSourceRegistration::builder(source.endpoint("a")?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(room.entity_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
                .build()?])
            .operations([DistributedOperation::QueryEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
        let query = QueryDocument::builder().entities([room.entity_type.as_str()]).build()?;
        let snapshot_id = capture_current(&broker, &namespace, [query.clone(), query]).await?;
        let captured = broker
            .with_accept(Accept::any())
            .on_snapshot(&snapshot_id)
            .entities()
            .retrieve(&room.id)
            .send()
            .await?;
        expect_that!(captured.body(), has_attribute("temperature", any_attribute().value(9)), "{label}");
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
