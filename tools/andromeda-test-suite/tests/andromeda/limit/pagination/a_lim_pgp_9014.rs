//! A temporal page whose streams are cut is refused over the page byte ceiling where it stopped, and one under it is
//! served with the range its cut settled.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    namespace::Namespace,
    outcome::Upserted,
    paged_history::{has_range, stamp},
    problem::problem,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::{Accept, ContentRange, ContentRangeSize},
    model::{ErrorType, NgsiLdMediaType, Property, evolution::TemporalEntity},
    query::temporal_query,
};

/// Entities the collection holds; their rendered pages are what the ceiling is held against.
const ENTITIES: u32 = 9;

/// Instances of each Entity's one attribute, one a minute from minute 1: the page of 100 the front broker answers
/// without lastN ends on the 100th, and the 101st runs on beyond it.
const INSTANCES: u32 = 101;

/// Bytes of text in each instance: 101 of them stay under the 1,000,000 an entity may hold, and the 100 the cut keeps
/// render to about 948 kB, so eight such Entities stay under the 8 MiB ceiling and nine pass it.
const BLOB_BYTES: usize = 9_350;

/// Pins: Query Temporal Evolution of Entities without lastN over nine Entities of 101 `blob` instances of 9,350 bytes
/// each, one a minute from 2024-01-01T00:01:00Z, after 2024-01-01T00:00:00Z, cuts every stream at its 100th instance,
/// 2024-01-01T01:40:00Z, and answers 403 `TooManyResults` naming the ceiling with 8 of its 9 members written with
/// limit 9, and 206 with 8 Entities and the `Content-Range` 2024-01-01T00:00:00Z to 2024-01-01T01:40:00Z of unknown
/// size with limit 8
/// Clause: 4.11, 5.5.6, 5.5.9.1, 5.7.4, 6.3.10
/// Recorded: Andromeda configuration, not v1.9.1: the front broker answers at most 100 instances per attribute without
/// lastN (clause 6.3.10 leaves it to the implementation), so every stream is cut at its 100th instance
/// Recorded: clause 5.5.6 leaves the `TooManyResults` threshold to the broker; Andromeda refuses a page whose rendered
/// body passes `request_limits.max_page_body` (8 MiB on this stack) at the member that passes it, the cut a page is
/// answered at being settled before its first Entity is written
#[gtest]
#[tokio::test]
async fn a_lim_pgp_9014_a_cut_temporal_page_over_the_byte_ceiling_is_refused_where_it_stopped_and_served_under_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ceiling = SuiteConfig::get()?.budget(Budget::PageBytes)?;
    let blob_type = namespace.entity_type("Blob")?;
    for index in 0..ENTITIES {
        let start = TemporalEntity::builder()
            .id(namespace.urn("Blob", format!("{index:04}"))?)
            .entity_type(blob_type.clone());
        let evolution = (0..INSTANCES)
            .try_fold(start, |builder, instance| -> Result<_> {
                Ok(builder.property("blob", Property::builder("x".repeat(BLOB_BYTES)).observed_at(stamp(instance + 1)?)))
            })?
            .build()?;
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    let over = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::after(stamp(0)?))
        .entity_type(&blob_type)
        .limit(ENTITIES)
        .send()
        .await;
    expect_that!(
        &over,
        problem(StatusCode::FORBIDDEN, ErrorType::TooManyResults)
            .with_detail_containing(&format!("with 8 of its 9 members written, more than the {ceiling} bytes one page may hold"))
    );
    let under = broker
        .with_heads()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::after(stamp(0)?))
        .entity_type(&blob_type)
        .limit(ENTITIES - 1)
        .send()
        .await?;
    expect_that!(under.status, eq(StatusCode::PARTIAL_CONTENT));
    expect_that!(
        under.head.typed::<ContentRange>().valid(),
        some(has_range(stamp(0)?, stamp(100)?, ContentRangeSize::Unknown))
    );
    expect_that!(under.outcome.items(), len(eq(usize::try_from(ENTITIES - 1)?)));
    Ok(())
}
