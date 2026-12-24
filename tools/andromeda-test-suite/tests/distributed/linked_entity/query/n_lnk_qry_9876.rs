//! A hop of q judges a linked Entity in parts by all of them, on the first page and on the pages of an `EntityMap`.

use andromeda_test_suite::{
    broker,
    received_status::ExpectedStatus,
    split_garages::{GarageFilter, SplitGarages},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{EntityMapRequest, ResultsCount},
    },
    model::NgsiLdMediaType,
    query::Join,
};

/// Pins: over Garages with a `speed` here and a `level` at broker B, Garages at broker B alone, and Cars at either broker
/// parked in one of them, Query Entities with `splitEntities` true and a q asking for a Garage with a `level` above 5
/// answers every Car, with one asking for a `speed` below 5 the Cars of the Garages in parts, and with one asking for both
/// the same Cars, although neither broker holds both. With `splitEntities` false a Car is judged by the Garage the broker
/// holding the Car reaches first. Each counts what it answers, and an `EntityMap` of the query answers the same Cars and
/// count two to a page
/// Clause: 4.3.6.7, 5.7.2.4, 5.5.9.3, 5.5.14, 6.3.13
/// Recorded: Table 5.2.23-1 has split Entities "taken into account when applying any kind of filters (q, geoQ, scopeQ,
/// Attributes etc.)"
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9876_a_hop_judges_a_linked_entity_in_parts_by_all_of_them() -> Result<()> {
    let garages = SplitGarages::place().await?;
    let broker = broker::front()?;
    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for (index, GarageFilter { q, splitting, cars }) in GarageFilter::all().into_iter().enumerate() {
        let expected = garages.cars(cars)?;
        let count = u32::try_from(expected.len())?;
        let entities = reading.entities();
        let query = || {
            entities
                .query()
                .entity_type(&garages.car_type)
                .q(q.clone())
                .join(Join::Inline)
                .split_entities(splitting)
                .count(ResultsCount::Include)
        };
        let whole = query().send().await?;
        let answered: Vec<_> = whole.items().iter().map(|car| car.id.clone()).collect();
        expect_that!(answered, container_eq(expected.clone()), "filter {index}");
        expect_that!(whole.total(), some(eq(u64::from(count))), "filter {index}");

        let with_heads = reading.with_heads();
        let created = with_heads
            .entities()
            .query()
            .entity_type(&garages.car_type)
            .q(q.clone())
            .join(Join::Inline)
            .split_entities(splitting)
            .count(ResultsCount::Include)
            .limit(2)
            .entity_map(&EntityMapRequest::returned())
            .send()
            .await?
            .expecting(StatusCode::CREATED)?;
        let reused = EntityMapRequest::reuse(created.entity_map().valid().or_fail()?.clone());
        let mut paged: Vec<_> = created.items().iter().map(|car| car.id.clone()).collect();
        expect_that!(created.total(), some(eq(u64::from(count))), "the created map of filter {index}");
        for offset in (2..count).step_by(2) {
            let page = query().limit(2).offset(offset).entity_map(&reused).send().await?;
            expect_that!(page.total(), some(eq(u64::from(count))), "filter {index} from {offset}");
            paged.extend(page.items().iter().map(|car| car.id.clone()));
        }
        expect_that!(paged, container_eq(expected), "the pages of the map of filter {index}");
    }
    Ok(())
}
