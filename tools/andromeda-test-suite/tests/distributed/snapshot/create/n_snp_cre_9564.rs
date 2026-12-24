//! An Attribute a Context Source answers without its times leaves none of its own in a Snapshot beside the ones another
//! query retrieved.

use andromeda_test_suite::{
    broker,
    captured_rooms::capture_current,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::Room,
    source_answer,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::SystemAttributes},
    model::{DateTime, Entity, Property},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
    snapshot::QueryDocument,
};
use wiremock::{
    Mock,
    matchers::{method, path},
};

/// Pins: a source answers one entity query of a Snapshot with a temperature 9 of a Room, without `createdAt` and
/// `modifiedAt` for either, and another with 3, both created at 08:00 and modified at 09:00, in either order. The Snapshot
/// holds the 3, and the Room and the temperature as created at 08:00 and modified at 09:00
/// Clause: 5.16.1.4, 4.5.5.3, 4.8
/// Recorded: retrieving an Attribute neither enters nor modifies it, so a time the Snapshot gives one that is answered
/// without gives way to one a Context Source answers
#[gtest]
#[tokio::test]
async fn n_snp_cre_9564_a_time_a_source_left_out_gives_way_to_an_answered_one() -> Result<()> {
    let broker = broker::front()?;
    let (created, modified): (DateTime, DateTime) = ("2026-11-06T08:00:00Z".parse()?, "2026-11-06T09:00:00Z".parse()?);
    for (label, is_dated_first) in [("the dated first", true), ("the dated last", false)] {
        let namespace = Namespace::fresh();
        let source = ContextSource::start().await?;
        let room = Room::of(&namespace, 1)?;
        let answer = |is_dated: bool| -> Result<Entity<_>> {
            let version = Entity::output_builder().id(room.id.clone()).entity_type(room.entity_type.clone());
            Ok(if is_dated {
                let temperature = Property::output_builder(Property::builder(3)).created_at(created).modified_at(modified);
                version
                    .created_at(created)
                    .modified_at(modified)
                    .output_attribute("temperature", temperature)
                    .build()?
            } else {
                version.property("temperature", Property::builder(9)).build()?
            })
        };
        let answers = [is_dated_first, !is_dated_first]
            .into_iter()
            .map(|is_dated| Ok(source_answer::entities(&[answer(is_dated)?])))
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
            .system_attributes(SystemAttributes::Include)
            .send()
            .await?;
        expect_that!(captured.body(), eq(&answer(true)?), "{label}");
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
