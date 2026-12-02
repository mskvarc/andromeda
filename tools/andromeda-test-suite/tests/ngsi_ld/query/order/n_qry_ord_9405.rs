//! The nearest Vehicles of a circle far from the `orderFrom` reference page as the plain sort does, a line reaching
//! into it from beside the reference first.

use andromeda_test_suite::{
    broker,
    far_circle_fleet::{ORIGIN, offset, point},
    identity_matcher::ids_in_order,
    lens_circle_fleet::{CENTRE, PlacedVehicle, RADIUS_M, lens_circle_fleet, nearest_first},
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{
        Entity,
        NgsiLdMediaType,
        geometry::{LineString, Position, Shape},
    },
    query::{
        Locality,
        geoquery,
        ordering::{OrderBy, builders::EntityOrderingBuilder},
    },
};
use std::iter::once;

/// The page size.
const PAGE: u32 = 100;

/// Pins: 400 Vehicles on a spiral inside a 2 km circle centred 7.0 km east of the reference, from 5.08 km to 8.93 km
/// from it, no two within 8 mm of one distance, with identifiers running against that order; 1 950 Vehicles within
/// 2.6 km of the reference, outside the circle; and one Vehicle whose `location` is a `LineString` from 10 m north of
/// the reference to the circle's centre: `near;maxDistance==2000` around the centre with `orderBy=location;dist-asc`
/// from the reference answers the line first, measured 10 m from the reference, then the 400 inside by their distance
/// on the sphere, on every page of 100, and each page equals the counted page, which sorts the whole selection. The
/// first page's 100 matches reach a third of the way across the circle, so its horizon cuts across the circle while
/// the line's box spans from the reference to the centre
/// Clause: 4.10, 4.23.1, 4.23.2, 5.5.9
#[gtest]
#[tokio::test]
async fn n_qry_ord_9405_a_circle_far_from_the_origin_pages_as_the_plain_sort_with_a_line_reaching_into_it_first() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let line_id = namespace.urn("Vehicle", "line")?;
    let fleet = lens_circle_fleet(&namespace, &vehicle_type)?;
    let start = offset(ORIGIN, 0.0, 10.0);
    let line = Entity::builder()
        .id(line_id.clone())
        .entity_type(vehicle_type.clone())
        .geo_property(
            "location",
            Shape::LineString(LineString::try_new(vec![
                Position::try_new(start.0, start.1)?,
                Position::try_new(CENTRE.0, CENTRE.1)?,
            ])?),
        )
        .build()?;
    let entities: Vec<_> = once(line).chain(fleet.entities).collect();
    for batch in entities.chunks(1_000) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let line_placed = PlacedVehicle {
        metres: 10.0,
        id: line_id,
        at: start,
    };
    let expected = nearest_first(once(line_placed).chain(fleet.inside));
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let ordering = || -> Result<EntityOrderingBuilder> { Ok(EntityOrderingBuilder::from("location;dist-asc".parse::<OrderBy>()?).origin(point(ORIGIN)?)) };
    for skipped in (0..expected.len()).step_by(usize::try_from(PAGE)?) {
        let held = expected.get(skipped..expected.len().min(skipped + usize::try_from(PAGE)?)).unwrap_or_default();
        let page = json
            .entities()
            .query()
            .entity_type(&vehicle_type)
            .locality(Locality::Local)
            .geo_q(geoquery::near_max(RADIUS_M, point(CENTRE)?).build()?)
            .ordering(ordering()?)
            .limit(PAGE)
            .offset(u32::try_from(skipped)?)
            .send()
            .await?;
        expect_that!(page.items(), ids_in_order(held), "offset {skipped}");
        let counted = json
            .entities()
            .query()
            .entity_type(&vehicle_type)
            .locality(Locality::Local)
            .geo_q(geoquery::near_max(RADIUS_M, point(CENTRE)?).build()?)
            .ordering(ordering()?)
            .limit(PAGE)
            .offset(u32::try_from(skipped)?)
            .count(ResultsCount::Include)
            .send()
            .await?;
        expect_that!(counted.items(), ids_in_order(held), "counted, offset {skipped}");
    }
    Ok(())
}
