//! The error of a failed purge names only Entities of a type the Context Source was asked for.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    outcome::Done,
    partial_outcome::PartialSuccess,
    report_matcher::batch_error,
    source_answer,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::{Entity, EntityId},
    query::type_selection,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Where the source gets its purges.
const ENTITIES: &str = "/ngsi-ld/v1/entities";

/// `ids` in the order of their text, which the report doesn't promise.
fn sorted(mut ids: Vec<EntityId>) -> Vec<EntityId> {
    ids.sort_unstable_by_key(ToString::to_string);
    ids
}

/// Pins: of an inclusive registration for Trams whose source answers 503, Purge Entities of the types Tram and Vehicle
/// answers 207 with the locally held Entities in success and one error, under that registration, which names the
/// registration while a Vehicle alone is held here, with the purge naming its id as well, and the Tram once one is held
/// here too
/// Clause: 5.6.21.4, 5.2.17
/// Recorded: Table 5.2.17-1 has the `entityId` of an error be the Entity it is about, and clause 5.12 matches the Vehicle
/// with no registration for Trams
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9920_the_error_of_a_failed_purge_names_only_entities_of_a_type_asked_for() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let [tram_type, vehicle_type] = [namespace.entity_type("Tram")?, namespace.entity_type("Vehicle")?];
    let [tram_id, vehicle_id] = [namespace.urn("Tram", 1)?, namespace.urn("Vehicle", 1)?];
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(tram_type.clone())]).build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::PurgeEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);
    source
        .answer(Method::DELETE, ENTITIES, source_answer::status(StatusCode::SERVICE_UNAVAILABLE))
        .await?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 5)
        .build()?;
    let tram = Entity::builder()
        .id(tram_id.clone())
        .entity_type(tram_type.clone())
        .property("speed", 5)
        .build()?;
    // Table 5.2.17-1 needs an entity for every error, and the registration stands for one where none is known.
    let unknown_tram: EntityId = registration_id.to_string().parse()?;
    for (held, asked, purged, reported) in [
        (vec![&vehicle], None, vec![vehicle_id.clone()], &unknown_tram),
        (vec![&vehicle], Some(vec![vehicle_id.clone()]), vec![vehicle_id.clone()], &unknown_tram),
        (vec![&vehicle, &tram], None, vec![tram_id.clone(), vehicle_id], &tram_id),
    ] {
        for entity in held {
            broker.entities().create(entity).send().await?.done()?;
        }
        let report = broker
            .entities()
            .purge()
            .entity_type(type_selection::entity_type(&tram_type).or(&vehicle_type))
            .maybe_ids(asked)
            .send()
            .await?
            .partial()?;
        expect_that!(sorted(report.success), container_eq(purged));
        expect_that!(report.errors, elements_are![batch_error().registration(&registration_id).entity(reported)]);
    }
    Ok(())
}
