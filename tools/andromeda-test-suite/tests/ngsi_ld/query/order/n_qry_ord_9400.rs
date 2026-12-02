//! Entities at one distance order by identifier across every page boundary.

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

/// Pins: four Entities 0.0045 degrees north, west, east and south of [0, 0], each 500.4 m from it on the sphere,
/// with identifiers in that order of letters d, a, c and b, a fifth 0.001 degrees north (111 m) and a sixth 0.009
/// degrees east (1 000.8 m): `orderBy=location;dist-asc` with `orderFrom` [0, 0] answers the near one, the four tied
/// ones by identifier, then the far one, on the whole page and on every page of 1, 2 and 3, so a page boundary
/// falling between tied Entities splits them in identifier order
/// Clause: 4.23.1, 4.23.2, 5.5.9
#[gtest]
#[tokio::test]
async fn n_qry_ord_9400_entities_at_one_distance_order_by_identifier_across_every_page_boundary() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let marker_type = namespace.entity_type("Marker")?;
    // At the equator a degree of latitude and a degree of longitude span the same arc of the sphere, and the
    // spherical measure of each offset takes the same operations, so the four distances are equal to the last bit.
    let placed = [
        ("d", 0.0, 0.0045),
        ("a", -0.0045, 0.0),
        ("c", 0.0045, 0.0),
        ("b", 0.0, -0.0045),
        ("near", 0.0, 0.001),
        ("far", 0.009, 0.0),
    ];
    let mut entities = Vec::new();
    for (name, longitude, latitude) in placed {
        entities.push(
            Entity::builder()
                .id(namespace.urn("Marker", name)?)
                .entity_type(marker_type.clone())
                .geo_property("location", Shape::Point(Position::try_new(longitude, latitude)?))
                .build()?,
        );
    }
    broker.entities().batch_create(&entities).send().await?.done()?;
    let expected: Vec<EntityId> = ["near", "a", "b", "c", "d", "far"]
        .into_iter()
        .map(|name| -> Result<EntityId> { Ok(namespace.urn("Marker", name)?) })
        .collect::<Result<Vec<EntityId>>>()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for limit in [1_usize, 2, 3, 6] {
        for offset in 0..=expected.len() {
            let held = expected.get(offset..expected.len().min(offset + limit)).unwrap_or_default();
            let page = json
                .entities()
                .query()
                .entity_type(&marker_type)
                .locality(Locality::Local)
                .ordering(EntityOrderingBuilder::from("location;dist-asc".parse::<OrderBy>()?).origin(Shape::Point(Position::try_new(0.0, 0.0)?)))
                .limit(u32::try_from(limit)?)
                .offset(u32::try_from(offset)?)
                .send()
                .await?;
            expect_that!(page.items(), ids_in_order(held), "limit {limit} offset {offset}");
        }
    }
    Ok(())
}
