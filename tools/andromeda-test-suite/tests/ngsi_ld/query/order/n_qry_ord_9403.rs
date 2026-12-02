//! The nearest matches of a geo-query far from the `orderFrom` reference page in distance order.

use andromeda_test_suite::{
    broker,
    far_circle_fleet::{CENTRE, ORIGIN, RADIUS_M, far_circle_fleet, point},
    identity_matcher::ids_in_order,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::NgsiLdMediaType,
    query::{
        Locality,
        geoquery,
        ordering::{OrderBy, builders::EntityOrderingBuilder},
    },
};

/// The page size.
const PAGE: u32 = 100;

/// Pins: 150 Vehicles inside a 1 km circle centred 5.02 km east of the reference, spread from 780 m west to 785 m
/// east of its centre in steps of 10.5 m and up to 200 m north or south of it, so their distances from the reference
/// differ by at least 5.8 m, with identifiers running against that order, and 1 950 Vehicles within 2.6 km of the
/// reference, at least 2.4 km from the centre: `near;maxDistance==1000` around the centre with
/// `orderBy=location;dist-asc` from the reference answers the 100 inside nearest the reference on its first page of
/// 100, in the order of their distance on the sphere, and the other 50 on the second
/// Clause: 4.10, 4.23.1, 5.5.9
#[gtest]
#[tokio::test]
async fn n_qry_ord_9403_the_nearest_vehicles_inside_a_circle_far_from_the_origin_page_in_distance_order() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let fleet = far_circle_fleet(&namespace, &vehicle_type)?;
    for batch in fleet.entities.chunks(1_000) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let nearest_first = fleet.inside_nearest_first;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for skipped in [0, PAGE] {
        let start = usize::try_from(skipped)?;
        let held = nearest_first
            .get(start..nearest_first.len().min(start + usize::try_from(PAGE)?))
            .unwrap_or_default();
        let page = json
            .entities()
            .query()
            .entity_type(&vehicle_type)
            .locality(Locality::Local)
            .geo_q(geoquery::near_max(RADIUS_M, point(CENTRE)?).build()?)
            .ordering(EntityOrderingBuilder::from("location;dist-asc".parse::<OrderBy>()?).origin(point(ORIGIN)?))
            .limit(PAGE)
            .offset(skipped)
            .send()
            .await?;
        expect_that!(page.items(), ids_in_order(held), "offset {skipped}");
    }
    Ok(())
}
