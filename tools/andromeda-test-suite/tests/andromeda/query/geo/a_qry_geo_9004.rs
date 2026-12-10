//! A deleted located Entity leaves geo answers.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        NgsiLdMediaType,
        geometry::{Position, Shape},
    },
    query::geoquery,
};
use std::slice::from_ref;

/// Pins: of two located Entities in one place, a `near;maxDistance==500` Query Entities answers both, and once
/// Delete Entity removed one, it answers the other alone
/// Clause: 4.10, 5.6.6, 5.7.2
/// Recorded: Andromeda extension, not v1.9.1: the in-memory spatial index may keep a deleted Entity as a candidate
/// until it is rebuilt, and the store, which reads every candidate's own location, drops it from the answer
#[gtest]
#[tokio::test]
async fn a_qry_geo_9004_a_deleted_located_entity_leaves_geo_answers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let kept_id = namespace.urn("Kiosk", 1)?;
    let deleted_id = namespace.urn("Kiosk", 2)?;
    let kiosk_type = namespace.entity_type("Kiosk")?;
    let here = || Position::try_new(13.40, 52.52);
    let kiosks = [kept_id.clone(), deleted_id.clone()]
        .into_iter()
        .map(|id| -> Result<Entity<_>> {
            Ok(Entity::builder()
                .id(id)
                .entity_type(kiosk_type.clone())
                .geo_property("location", Shape::Point(here()?))
                .build()?)
        })
        .collect::<Result<Vec<_>>>()?;
    broker.entities().batch_create(&kiosks).send().await?.done()?;
    let both = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .geo_q(geoquery::near_max(500, Shape::Point(here()?)))
        .entity_type(&kiosk_type)
        .send()
        .await?;
    expect_that!(both.items(), ids_in_order(&[kept_id.clone(), deleted_id.clone()]));
    broker.entities().delete(&deleted_id).send().await?.done()?;
    let left = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .geo_q(geoquery::near_max(500, Shape::Point(here()?)))
        .entity_type(&kiosk_type)
        .send()
        .await?;
    expect_that!(left.items(), ids_in_order(from_ref(&kept_id)));
    Ok(())
}
