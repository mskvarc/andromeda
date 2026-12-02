//! A distance ordering measures across the antimeridian on every page.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        EntityId,
        NgsiLdMediaType,
        geometry::{Position, Shape},
    },
    query::{
        Locality,
        ordering::{OrderBy, builders::EntityOrderingBuilder},
    },
};

/// Pins: with `orderFrom` [179.999, 0], Entities at [179.998, 0] (111 m), [-179.998, 0] (333.6 m across the
/// antimeridian), [179.99, 0] (1 000.8 m) and [-179.9, 0] (11.0 km across it), `orderBy=location;dist-asc`
/// answers them in that order on the whole page and on every page of 1 and 2, the planar order of the
/// coordinates notwithstanding
/// Clause: 4.23.1, 5.5.9
#[gtest]
#[tokio::test]
async fn n_qry_ord_9401_a_distance_ordering_measures_across_the_antimeridian_on_every_page() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let buoy_type = namespace.entity_type("Buoy")?;
    let placed = [("w1", 179.99), ("e2", -179.9), ("w3", 179.998), ("e4", -179.998)];
    let mut entities = Vec::new();
    for (name, longitude) in placed {
        entities.push(
            Entity::builder()
                .id(namespace.urn("Buoy", name)?)
                .entity_type(buoy_type.clone())
                .geo_property("location", Shape::Point(Position::try_new(longitude, 0.0)?))
                .build()?,
        );
    }
    broker.entities().batch_create(&entities).send().await?.done()?;
    let expected: Vec<EntityId> = ["w3", "e4", "w1", "e2"]
        .into_iter()
        .map(|name| -> Result<EntityId> { Ok(namespace.urn("Buoy", name)?) })
        .collect::<Result<Vec<EntityId>>>()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for limit in [1_usize, 2, 4] {
        for offset in 0..=expected.len() {
            let held = expected.get(offset..expected.len().min(offset + limit)).unwrap_or_default();
            let page = json
                .entities()
                .query()
                .entity_type(&buoy_type)
                .locality(Locality::Local)
                .ordering(EntityOrderingBuilder::from("location;dist-asc".parse::<OrderBy>()?).origin(Shape::Point(Position::try_new(179.999, 0.0)?)))
                .limit(u32::try_from(limit)?)
                .offset(u32::try_from(offset)?)
                .send()
                .await?;
            expect_that!(page.items(), ids_in_order(held), "limit {limit} offset {offset}");
        }
    }
    Ok(())
}
