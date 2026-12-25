//! A purge with `drop` or `keep` under an `EntityMap` names at a Context Source only the Attributes its registration names.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    forwarded_query::query_values,
    namespace::Namespace,
    outcome::Done,
    received_status::ExpectedStatus,
    source_answer,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{headers::Accept, operation::EntityMapRequest},
    model::{AttributeName, Entity},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Where the source gets its queries and its purges.
const ENTITIES: &str = "/ngsi-ld/v1/entities";

/// Pins: under an `EntityMap` of one Vehicle at a Context Source whose registration names the speed alone, Purge Entities
/// answers 204, and the source gets the id of the Vehicle with `drop` speed for a `drop` of speed and owner and for a
/// `keep` of owner, and no purge for a `drop` of owner and for a `keep` of speed
/// Clause: 4.3.6.1, 5.6.21.4, 5.5.14
/// Recorded: clause 4.3.6.1 has "all constraints specified in the registration" respected, "attribute names" among them
#[gtest]
#[tokio::test]
async fn n_fed_wrt_9917_drop_and_keep_under_an_entity_map_name_only_registered_attributes() -> Result<()> {
    let (speed, owner) = ("speed".parse::<AttributeName>()?, "owner".parse::<AttributeName>()?);
    let both = vec![speed.clone(), owner.clone()];
    for (dropped, kept, is_asked) in [
        (Some(both), None, true),
        (None, Some(vec![owner.clone()]), true),
        (Some(vec![owner.clone()]), None, false),
        (None, Some(vec![speed.clone()]), false),
    ] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let source = ContextSource::start().await?;
        let vehicle_type = namespace.entity_type("Vehicle")?;
        let vehicle_id = namespace.urn("Vehicle", 1)?;
        let held = Entity::output_builder()
            .id(vehicle_id.clone())
            .entity_type(vehicle_type.clone())
            .property(speed.clone(), 60)
            .build()?;
        source.answer(Method::GET, ENTITIES, source_answer::entities(&[held])).await?;
        source.answer(Method::DELETE, ENTITIES, source_answer::status(StatusCode::NO_CONTENT)).await?;
        let registration_id = namespace.registration_id(1)?;
        let registration = CSourceRegistration::builder(source.root_endpoint()?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(vehicle_type.clone())])
                .property_names([speed.clone()])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::QueryEntity, DistributedOperation::PurgeEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        let _cleanup = Cleanup::of(&broker).registration(&registration_id);
        let page = broker
            .with_heads()
            .with_accept(Accept::any())
            .entities()
            .query()
            .entity_type(&vehicle_type)
            .entity_map(&EntityMapRequest::returned())
            .send()
            .await?
            .expecting(StatusCode::CREATED)?;

        broker
            .entities()
            .purge()
            .entity_type(&vehicle_type)
            .entity_map(page.entity_map().valid().or_fail()?)
            .maybe_drop(dropped.clone())
            .maybe_keep(kept.clone())
            .send()
            .await?
            .done()?;
        let purges = source.received_on(Method::DELETE, ENTITIES).await?;
        let named: Vec<_> = purges
            .iter()
            .map(|purge| ["id", "drop", "keep"].map(|name| query_values(purge, name).join(" ")))
            .collect();
        let expected = is_asked.then(|| [vehicle_id.to_string(), "speed".to_owned(), String::new()]);
        expect_that!(named, container_eq(Vec::from_iter(expected)), "drop {dropped:?} keep {kept:?}");
    }
    Ok(())
}
