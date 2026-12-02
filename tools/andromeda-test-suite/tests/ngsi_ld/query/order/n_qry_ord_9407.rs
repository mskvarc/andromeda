//! Vehicles tied at the horizon of a page whose circle straddles that horizon's edge order by identifier on every
//! page, as the plain sort orders them.

use andromeda_test_suite::{
    broker,
    far_circle_fleet::{ORIGIN, point},
    identity_matcher::ids_in_order,
    lens_circle_fleet::{CENTRE, PlacedVehicle, RADIUS_M, lens_circle_fleet, nearest_first},
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{Entity, NgsiLdMediaType},
    query::{
        Locality,
        geoquery,
        ordering::{OrderBy, builders::EntityOrderingBuilder},
    },
};

/// How many Vehicles stand where the 100th nearest inside the circle stands, beside it.
const TIED: u32 = 8;

/// Pins: 400 Vehicles on a spiral inside a 2 km circle centred 7.0 km east of the reference, with identifiers running
/// against their distance order, eight more standing exactly where the 100th nearest of them stands, with identifiers
/// on either side of its own, and 1 950 Vehicles within 2.6 km of the reference, outside the circle:
/// `near;maxDistance==2000` around the centre with `orderBy=location;dist-asc` from the reference answers the 99
/// nearest, then the nine at the 100th distance by identifier, then the rest by distance, on every page of 100 and on
/// pages of 4 from the 97th to the 112th match, so a page's horizon, the distance of its last needed match, falls on
/// the tie inside the circle and its boundary splits the tied Vehicles in identifier order; each page equals the
/// counted page, which sorts the whole selection
/// Clause: 4.10, 4.23.1, 4.23.2, 5.5.9
#[gtest]
#[tokio::test]
async fn n_qry_ord_9407_vehicles_tied_at_the_horizon_inside_a_circle_it_cuts_order_by_identifier_on_every_page() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let mut fleet = lens_circle_fleet(&namespace, &vehicle_type)?;
    let hundredth = fleet.inside.get(99).cloned().or_fail()?;
    let mut tied = Vec::new();
    for j in 1..=TIED {
        let id = namespace.urn("Vehicle", format!("inside-{:03}-tied", (j * 53) % 400))?;
        fleet.entities.push(
            Entity::builder()
                .id(id.clone())
                .entity_type(vehicle_type.clone())
                .geo_property("location", point(hundredth.at)?)
                .build()?,
        );
        tied.push(PlacedVehicle { id, ..hundredth.clone() });
    }
    for batch in fleet.entities.chunks(1_000) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    let expected = nearest_first(fleet.inside.into_iter().chain(tied));
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let ordering = || -> Result<EntityOrderingBuilder> { Ok(EntityOrderingBuilder::from("location;dist-asc".parse::<OrderBy>()?).origin(point(ORIGIN)?)) };
    let windows = (0..expected.len())
        .step_by(100)
        .map(|skipped| (100, skipped))
        .chain((96..112).step_by(4).map(|skipped| (4, skipped)));
    for (limit, skipped) in windows {
        let held = expected.get(skipped..expected.len().min(skipped + limit)).unwrap_or_default();
        let page = json
            .entities()
            .query()
            .entity_type(&vehicle_type)
            .locality(Locality::Local)
            .geo_q(geoquery::near_max(RADIUS_M, point(CENTRE)?).build()?)
            .ordering(ordering()?)
            .limit(u32::try_from(limit)?)
            .offset(u32::try_from(skipped)?)
            .send()
            .await?;
        expect_that!(page.items(), ids_in_order(held), "limit {limit} offset {skipped}");
        let counted = json
            .entities()
            .query()
            .entity_type(&vehicle_type)
            .locality(Locality::Local)
            .geo_q(geoquery::near_max(RADIUS_M, point(CENTRE)?).build()?)
            .ordering(ordering()?)
            .limit(u32::try_from(limit)?)
            .offset(u32::try_from(skipped)?)
            .count(ResultsCount::Include)
            .send()
            .await?;
        expect_that!(counted.items(), ids_in_order(held), "counted, limit {limit} offset {skipped}");
    }
    Ok(())
}
