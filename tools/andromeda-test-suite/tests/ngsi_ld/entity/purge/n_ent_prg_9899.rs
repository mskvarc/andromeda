//! A purge under an `EntityMap` deletes the mapped Entities its own idPattern matches and no other.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::EntityMapRequest},
    model::{Entity, NgsiLdMediaType},
};

/// Pins: Purge Entities by type and an `idPattern` that names Buildings a-1 and a-2, under the `NGSILD-EntityMap` header of
/// a map of those and b-1, deletes the two it matches and leaves b-1, as well as a-3, which was created after the map
/// Clause: 5.5.14, 5.6.21.4, 6.4.3.3
#[gtest]
#[tokio::test]
async fn n_ent_prg_9899_a_purge_under_a_map_deletes_the_mapped_entities_its_pattern_matches() -> Result<()> {
    let namespace = Namespace::fresh();
    let reading = broker::front()?.with_accept(Accept::new(NgsiLdMediaType::Json));
    let entities = reading.entities();
    let building_type = namespace.entity_type("Building")?;
    let building = |name: &str| -> Result<_> {
        Ok(Entity::builder()
            .id(namespace.urn("Building", name)?)
            .entity_type(building_type.clone())
            .build()?)
    };
    entities
        .batch_create(&[building("a-1")?, building("a-2")?, building("b-1")?])
        .send()
        .await?
        .done()?;
    let created = entities
        .query()
        .entity_type(&building_type)
        .entity_map(&EntityMapRequest::returned())
        .send()
        .await?;
    let map = created.entity_map().valid().or_fail()?;
    entities.create(&building("a-3")?).send().await?.done()?;

    entities
        .purge()
        .entity_type(&building_type)
        .id_pattern(namespace.id_pattern_ending("Building", "a-.*")?)
        .entity_map(map)
        .send()
        .await?
        .done()?;

    let left = entities.query().entity_type(&building_type).send().await?;
    let left: Vec<_> = left.items().iter().map(|building| building.id.clone()).collect();
    expect_that!(left, container_eq([namespace.urn("Building", "a-3")?, namespace.urn("Building", "b-1")?]));
    Ok(())
}
