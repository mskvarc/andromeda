//! A part holding nothing in the window names no type of the entity.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    raw_temporal,
    shared_ponds::{depth_at, ponds_at},
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: over a Pond broker A holds as a Pond and a Lake, its depth observed at 08:00, and broker B as a Pond, its depth
/// observed at 08:30, Query Temporal Evolution from 08:20 on under `splitEntities` answers the one type Pond as a string,
/// normalized and as `aggregatedValues` max, without a filter and under q=depth>0, and from 07:00 on both types
/// Clause: 5.7.4.4, 4.5.1
/// Recorded: step S1 selects the entities with an instance in the window, so a part without one is in no result
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7514_a_part_holding_nothing_in_the_window_names_no_type() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let pond_id = namespace.urn("Pond", 1)?;
    let (pond_type, lake_type) = (namespace.entity_type("Pond")?, namespace.entity_type("Lake")?);
    for (holder, held) in [
        (&broker, depth_at(&pond_id, &[&pond_type, &lake_type], 0, 1)?),
        (&broker_b, depth_at(&pond_id, &[&pond_type], 30, 3)?),
    ] {
        holder.temporal().create_or_update(&held).send().await?.created()?;
    }
    broker
        .registrations()
        .register(&ponds_at(&namespace, 1, &pond_type, broker::peer(PeerRole::B)?)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let normalized: &[(&str, &str)] = &[];
    let greatest = [("format", "aggregatedValues"), ("aggrMethods", "max")];
    for representation in [normalized, &greatest] {
        for filter in [None, Some(("q", "depth>0"))] {
            let asking = |opening| {
                let mut asking = vec![
                    ("type", pond_type.as_str()),
                    ("splitEntities", "true"),
                    ("timerel", "after"),
                    ("timeAt", opening),
                ];
                asking.extend(representation);
                asking.extend(filter);
                asking
            };
            let late = raw_temporal::query(&broker, &asking("2026-11-06T08:20:00Z")).await?;
            expect_that!(late.status(), eq(StatusCode::OK), "{representation:?} under {filter:?}");
            expect_that!(late.body(), json_equals("$[0].type", pond_type.as_str()), "{representation:?} under {filter:?}");
            let whole = raw_temporal::query(&broker, &asking("2026-11-06T07:00:00Z")).await?;
            expect_that!(whole.body(), json_count("$[0].type", 2), "{representation:?} under {filter:?}");
        }
    }
    Ok(())
}
