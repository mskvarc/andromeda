//! The pages of `q` terms a typed value index answers stay the same once the hub is upgraded and builds those indexes
//! again holding the Entity key and the instance's expiry.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    broker_process::BrokerProcess,
    broker_role::BrokerRole,
    clock_wait::wait_past,
    cursor_walk::{PagedIds, paged_ids},
    namespace::Namespace,
    outcome::Done,
};
use chrono::{TimeDelta, Utc};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryEntities},
    model::{DateTime, Entity, EntityId, EntityTypeName, Lossless, NgsiLdMediaType, Property, Relationship, Value},
    query::{
        Locality,
        builders::SelectorTypeBuilder,
        q::{self, builders::QueryBuilder},
    },
};
use std::result;

/// How many Vehicles the hub holds.
const VEHICLES: u32 = 300;

/// The page size of every page read.
const PAGE: u32 = 50;

/// The Vehicle whose `speed` instance expires a minute after it is created, one both terms of the first `q` keep
/// while it stands.
const EXPIRING: u32 = 2;

/// The pages `client` answers for the Vehicles of `vehicle_type` that `filter` keeps, [`PAGE`] at a time: by offset
/// from 0 up to the first page holding fewer, then by cursor from an empty `cursor` to the page linking no next page.
async fn pages(client: &BrokerClient, vehicle_type: &EntityTypeName, filter: &QueryBuilder) -> Result<PagedIds> {
    let json = client.with_accept(Accept::new(NgsiLdMediaType::Json));
    let selector = SelectorTypeBuilder::from(vehicle_type).build()?;
    let built = filter.clone().build()?;
    let walk = QueryEntities::builder()
        .entity_type(&selector)
        .q(&built)
        .locality(Locality::Local)
        .limit(PAGE)
        .format(Lossless::Normalized)
        .build();
    Ok(paged_ids(&json, &walk, (0..).step_by(usize::try_from(PAGE)?)).await?)
}

/// Pins: 300 Vehicles the hub created on v1.0.0, `speed` over 107 on every third, the third Vehicle's `speed` instance
/// expiring a minute later, `status` "moving" on every second, `inService` false on every fifth, `lastSeen` a `DateTime` cycling over nine days and `operator` a Relationship to
/// one of four Operators, answer Query Entities of type Vehicle with q speed>107;status=="moving", with q
/// inService==false;operator=="<the second Operator>" and with q lastSeen>=2026-11-05T00:00:00Z, limit 50, by offset
/// and by cursor once that instance expired, the same pages in the same order once the hub runs the working tree, each
/// walk holding exactly the Vehicles the terms keep in identifier order and the third Vehicle on no `speed` page
/// Clause: 4.9, 4.22, 5.5.9.1, 5.5.9.2
/// Recorded: the upgrade builds the typed value indexes again with the Entity key and the instance's expiry included,
/// and answers the same pages; clause 5.7.2 sets no order on the Entities a query without `orderBy` answers, and
/// Andromeda answers them in the order of their identifiers
#[gtest]
#[tokio::test]
async fn a_upg_tvl_0001_typed_value_terms_answer_the_same_pages_once_the_indexes_hold_the_entity_key() -> Result<()> {
    let namespace = Namespace::fresh();
    let hub = broker::client(BrokerRole::ValuesHub)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let speed = namespace.attribute("speed")?;
    let status = namespace.attribute("status")?;
    let in_service = namespace.attribute("inService")?;
    let last_seen = namespace.attribute("lastSeen")?;
    let operator = namespace.attribute("operator")?;
    let operators = (0..4)
        .map(|index| namespace.urn("Operator", index))
        .collect::<result::Result<Vec<EntityId>, _>>()?;
    let expiry = Utc::now() + TimeDelta::minutes(1);
    let expires_at: DateTime = expiry.format("%Y-%m-%dT%H:%M:%SZ").to_string().parse()?;
    let mut vehicles = Vec::new();
    let mut expected = [Vec::new(), Vec::new(), Vec::new()];
    for index in 0..VEHICLES {
        let id = namespace.urn("Vehicle", format!("{index:04}"))?;
        let fast = index % 3 == 2;
        let moving = index.is_multiple_of(2);
        let idle = index.is_multiple_of(5);
        let day = index % 9 + 1;
        let operated_by = &operators[usize::try_from(index % 4)?];
        if fast && moving && index != EXPIRING {
            expected[0].push(id.clone());
        }
        if idle && index % 4 == 1 {
            expected[1].push(id.clone());
        }
        if day >= 5 {
            expected[2].push(id.clone());
        }
        vehicles.push(
            Entity::builder()
                .id(id)
                .entity_type(vehicle_type.clone())
                .property(
                    speed.clone(),
                    Property::builder(i64::from(if fast { 120 } else { 60 } + index % 13)).maybe_expires_at((index == EXPIRING).then_some(expires_at)),
                )
                .property(status.clone(), if moving { "moving" } else { "parked" })
                .property(in_service.clone(), !idle)
                .property(last_seen.clone(), Value::from(format!("2026-11-{day:02}T12:00:00Z").parse::<DateTime>()?))
                .relationship(operator.clone(), Relationship::builder(operated_by.clone()).build()?)
                .build()?,
        );
    }
    for batch in vehicles.chunks(100) {
        hub.entities().batch_create(batch).send().await?.done()?;
    }
    wait_past(expiry.timestamp()).await;
    let since: DateTime = "2026-11-05T00:00:00Z".parse()?;
    let filters = [
        q::attr(&speed).gt(107).and(q::attr(&status).eq("moving")),
        q::attr(&in_service).eq(false).and(q::attr(&operator).eq(operators[1].clone())),
        q::attr(&last_seen).ge(since),
    ];
    let mut released = Vec::new();
    for (filter, kept) in filters.iter().zip(&expected) {
        let paged = pages(&hub, &vehicle_type, filter).await?;
        expect_that!(paged.by_offset.concat(), eq(kept), "release {filter:?}");
        expect_that!(paged.by_cursor.concat(), eq(kept), "release {filter:?}");
        released.push(paged);
    }

    BrokerProcess::of(BrokerRole::ValuesHub)?.upgrade().await?;
    for (filter, before) in filters.iter().zip(&released) {
        let after = pages(&hub, &vehicle_type, filter).await?;
        expect_that!(&after, eq(before), "upgraded {filter:?}");
    }
    Ok(())
}
