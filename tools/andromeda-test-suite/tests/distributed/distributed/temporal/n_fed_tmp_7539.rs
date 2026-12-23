//! An entity and an attribute whose instances a broker holds past the end of its first page are answered.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals, json_exists},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    paged_history::series,
    peer_role::PeerRole,
    raw_temporal,
};
use googletest::prelude::*;
use http::{StatusCode, header::CONTENT_RANGE};
use ngsi_ld::registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo};

/// The query parameters one part of a request carries.
type Parameters<'p> = &'p [(&'p str, &'p str)];

/// Pins: over a first entity of broker B with 150 speeds, one a minute, and a fuel 20 hours in, and a second with a speed 20
/// hours in, Query Temporal Evolution answers 206 with both, counts 2 and names the fuel without a value, in the
/// normalized representation and as `temporalValues`, with and without `splitEntities`. With attrs=speed it answers both
/// without the fuel, and limit=1 answers one on each of two pages and counts 2. Retrieve Temporal Evolution of the first
/// names the fuel without a value
/// Clause: 5.7.4.4, 5.7.3.4, 6.3.10, 6.3.13
/// Recorded: clause 6.3.10 limits "the time range of the response" of a 206, not the entities it is about, and clause
/// 5.7.4.4 keeps every entity with data in the interval. A broker names one whose instances lie past the end of its page by
/// `id` and `type`, and an attribute by an empty array, and so does the broker that merges its answer
/// Recorded: clause 6.3.10 leaves the page size to the implementation; the brokers page 100 instances per stream, their
/// `temporal.query.default_last_n`
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7539_what_a_broker_holds_past_the_end_of_its_page_is_named() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let speeds: Vec<(i32, u32)> = (0..150).map(|minute| (1, minute)).collect();
    let held = [series(&namespace, "1", &speeds, &[(40, 1200)])?, series(&namespace, "2", &[(2, 1200)], &[])?];
    for evolution in &held {
        broker_b.temporal().create_or_update(evolution).send().await?.created()?;
    }
    let entity_type = namespace.entity_type("PagedSeries")?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(entity_type.clone()).with_id_pattern(namespace.id_pattern("PagedSeries")?)])
            .build()?])
        .operations([DistributedOperation::RetrieveTemporal, DistributedOperation::QueryTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let window = [("timerel", "after"), ("timeAt", "2023-12-31T00:00:00Z")];
    let selecting = [window.as_slice(), &[("type", entity_type.as_str()), ("count", "true")]].concat();
    let (attrs, split, values) = (("attrs", "speed"), ("splitEntities", "true"), ("format", "temporalValues"));
    let (one, next) = (("limit", "1"), ("offset", "1"));
    let cases: [(Parameters<'_>, &[usize]); 9] = [
        (&[], &[0, 1]),
        (&[split], &[0, 1]),
        (&[values], &[0, 1]),
        (&[values, split], &[0, 1]),
        (&[attrs], &[0, 1]),
        (&[attrs, split], &[0, 1]),
        (&[one], &[0]),
        (&[one, next], &[1]),
        (&[one, next, split], &[1]),
    ];
    for (asked, answered) in cases {
        let asking = [selecting.as_slice(), asked].concat();
        let answer = raw_temporal::query(&broker, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::PARTIAL_CONTENT), "{asking:?}");
        expect_that!(answer.headers().contains_key(CONTENT_RANGE), eq(true), "{asking:?}");
        expect_that!(answer.headers().get("ngsild-results-count"), some(eq("2")), "{asking:?}");
        expect_that!(answer.body(), json_count("$", answered.len()), "{asking:?}");
        for (position, number) in answered.iter().enumerate() {
            expect_that!(
                answer.body(),
                json_equals(&format!("$[{position}].id"), held[*number].id.to_string()),
                "{asking:?}"
            );
        }
        if answered[0] == 0 {
            if asked.contains(&attrs) {
                expect_that!(answer.body(), json_absent("$[0].fuel"), "{asking:?}");
            } else {
                expect_that!(answer.body(), json_exists("$[0].fuel"), "{asking:?}");
                expect_that!(answer.body(), json_count("$[0].fuel", 0), "{asking:?}");
            }
        }
    }
    for representation in [&[][..], &[values]] {
        let asking = [window.as_slice(), representation].concat();
        let answer = raw_temporal::retrieve(&broker, &held[0].id, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::PARTIAL_CONTENT), "{asking:?}");
        expect_that!(answer.body(), json_exists("$.fuel"), "{asking:?}");
        expect_that!(answer.body(), json_count("$.fuel", 0), "{asking:?}");
    }
    Ok(())
}
