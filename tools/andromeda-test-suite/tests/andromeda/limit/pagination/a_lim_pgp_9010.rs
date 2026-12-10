//! A temporal page over the page byte ceiling is `TooManyResults`, and one under it is served.

use andromeda_test_suite::{broker, budget::Budget, config::SuiteConfig, namespace::Namespace, outcome::Upserted, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{DateTime, ErrorType, NgsiLdMediaType, Property, evolution::TemporalEntity},
    query::temporal_query,
};

/// Entities the collection holds; their rendered size is what the ceiling is held against.
const ENTITIES: u32 = 9;

/// Bytes of text in the one instance of each Entity, under the 1,000,000 an entity may hold.
const BLOB_BYTES: usize = 935_000;

/// Pins: Query Temporal Evolution of Entities over nine Entities of one 935,000-byte instance each, after
/// 2000-01-01, answers 200 with 8 Entities with limit 8, a page of about 7.5 MB under the ceiling of 8 MiB, and
/// answers 403 `TooManyResults` naming the ceiling with limit 9, both with `lastN` 1 and without it
/// Clause: 5.5.6, 5.5.9.1, 5.7.4
/// Recorded: clause 5.5.6 leaves the `TooManyResults` threshold to the broker; Andromeda refuses a page whose
/// rendered body passes `request_limits.max_page_body` (8 MiB on this stack) at the member that passes it, and clause
/// 5.5.9.1 makes the page size the requested limit, so a page over the ceiling is refused rather than served smaller
#[gtest]
#[tokio::test]
async fn a_lim_pgp_9010_a_temporal_page_over_the_byte_ceiling_is_too_many_results_and_one_under_it_is_served() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ceiling = SuiteConfig::get()?.budget(Budget::PageBytes)?;
    let blob_type = namespace.entity_type("Blob")?;
    for index in 0..ENTITIES {
        let evolution = TemporalEntity::builder()
            .id(namespace.urn("Blob", format!("{index:04}"))?)
            .entity_type(blob_type.clone())
            .property("blob", Property::builder("x".repeat(BLOB_BYTES)).observed_at("2026-01-01T00:00:00Z".parse()?))
            .build()?;
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    let start: DateTime = "2000-01-01T00:00:00Z".parse()?;
    for last_n in [Some(1), None] {
        let window = || match last_n {
            Some(count) => temporal_query::after(start).last_n(count),
            None => temporal_query::after(start),
        };
        let under = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .temporal()
            .query(window())
            .entity_type(&blob_type)
            .limit(ENTITIES - 1)
            .send()
            .await?;
        expect_that!(under.status(), eq(StatusCode::OK), "lastN {last_n:?}");
        expect_that!(under.items(), len(eq(usize::try_from(ENTITIES - 1)?)), "lastN {last_n:?}");
        let over = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .temporal()
            .query(window())
            .entity_type(&blob_type)
            .limit(ENTITIES)
            .send()
            .await;
        expect_that!(
            &over,
            problem(StatusCode::FORBIDDEN, ErrorType::TooManyResults).with_detail_containing(&format!("more than the {ceiling} bytes one page may hold")),
            "lastN {last_n:?}"
        );
    }
    Ok(())
}
