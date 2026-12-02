//! A self-crossing reference is measured, and filtered by, as its repair reaches.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        EntityId,
        NgsiLdMediaType,
        geometry::{LinearRing, Polygon, Position, Shape},
    },
    query::{
        Locality,
        geoquery,
        ordering::{OrderBy, builders::EntityOrderingBuilder},
    },
};
use std::slice;

/// How many Entities of the type carry no `location`.
const UNLOCATED: u32 = 2_100;

/// The bowtie crossing itself at (0, -60), its two long edges each read as an arc across the antimeridian.
fn bowtie() -> Result<Shape> {
    let ring = [(-170.0, -50.0), (170.0, -70.0), (170.0, -50.0), (-170.0, -70.0), (-170.0, -50.0)]
        .into_iter()
        .map(|(longitude, latitude)| -> Result<Position> { Ok(Position::try_new(longitude, latitude)?) })
        .collect::<Result<Vec<Position>>>()?;
    Ok(Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(ring)?])?))
}

/// Pins: with the bowtie `[-170, -50], [170, -70], [170, -50], [-170, -70]` as the reference, which a repair nodes at
/// `[0, -60]` and whose repaired edge from there to `[-170, -70]` runs along the great circle through
/// `[-86.1424, -87.772]`, an Entity at that point lies within `near;maxDistance==1000` and sorts first by
/// `location;dist-asc`, ahead of Entities 111.2 km and 1 112 km north of the vertex `[-170, -50]`; each page of 1
/// holds the Entity of its rank, the 2 100 Entities of the type without `location` sorting after the three
/// Clause: 4.10, 4.23.1, 5.5.9
#[gtest]
#[tokio::test]
async fn n_qry_ord_9402_a_self_crossing_reference_reaches_the_arcs_of_its_repair() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let station_type = namespace.entity_type("Station")?;
    let located = [("arc", -86.142_4, -87.772), ("near", -170.0, -49.0), ("far", -170.0, -40.0)];
    let mut entities = Vec::new();
    for (name, longitude, latitude) in located {
        entities.push(
            Entity::builder()
                .id(namespace.urn("Station", name)?)
                .entity_type(station_type.clone())
                .geo_property("location", Shape::Point(Position::try_new(longitude, latitude)?))
                .build()?,
        );
    }
    for n in 0..UNLOCATED {
        entities.push(
            Entity::builder()
                .id(namespace.urn("Station", format!("unlocated-{n:04}"))?)
                .entity_type(station_type.clone())
                .property("name", "unlocated")
                .build()?,
        );
    }
    for batch in entities.chunks(1000) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let nearest_first: Vec<EntityId> = ["arc", "near", "far"]
        .into_iter()
        .map(|name| -> Result<EntityId> { Ok(namespace.urn("Station", name)?) })
        .collect::<Result<Vec<EntityId>>>()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let within = json
        .entities()
        .query()
        .entity_type(&station_type)
        .locality(Locality::Local)
        .geo_q(geoquery::near_max(1000, bowtie()?).build()?)
        .send()
        .await?;
    expect_that!(within.items(), ids_in_order(&nearest_first[..1]), "near");
    for (offset, held) in nearest_first.iter().enumerate() {
        let page = json
            .entities()
            .query()
            .entity_type(&station_type)
            .locality(Locality::Local)
            .ordering(EntityOrderingBuilder::from("location;dist-asc".parse::<OrderBy>()?).origin(bowtie()?))
            .limit(1)
            .offset(u32::try_from(offset)?)
            .send()
            .await?;
        expect_that!(page.items(), ids_in_order(slice::from_ref(held)), "offset {offset}");
    }
    Ok(())
}
