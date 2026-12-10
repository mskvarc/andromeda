//! A page whose first Entities pass the page byte ceiling is refused naming where it stopped.

use andromeda_test_suite::{broker, budget::Budget, config::SuiteConfig, namespace::Namespace, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, ErrorType, NgsiLdMediaType},
};

/// Entities the collection holds, far more than one page under the ceiling can carry.
const ENTITIES: u32 = 20;

/// Entities a page under the ceiling carries: eight Entities of about 935 kB render to about 7.5 MB.
const FITTING: u32 = 8;

/// Bytes of text in the one Property of each Entity, under the 1,000,000 an entity may hold.
const BLOB_BYTES: usize = 935_000;

/// Pins: Query Entities over twenty Entities of 935,000 bytes each with limit 20 answers 403 `TooManyResults` whose
/// detail says the page stopped with 8 of its 20 members written and names the ceiling of 8 MiB, and with limit 8
/// answers 200 with the 8 Entities
/// Clause: 5.5.6, 5.5.9.1
/// Recorded: clause 5.5.6 leaves the `TooManyResults` threshold to the broker; Andromeda writes a page member by member
/// and refuses it at the member whose bytes take it past `request_limits.max_page_body` (8 MiB on this stack), so the
/// detail tells the client how many members fit
#[gtest]
#[tokio::test]
async fn a_lim_pgp_9009_a_page_whose_first_entities_pass_the_byte_ceiling_is_refused_naming_where_it_stopped() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ceiling = SuiteConfig::get()?.budget(Budget::PageBytes)?;
    let blob_type = namespace.entity_type("Blob")?;
    for index in 0..ENTITIES {
        let entity = Entity::builder()
            .id(namespace.urn("Blob", format!("{index:04}"))?)
            .entity_type(blob_type.clone())
            .property("blob", "x".repeat(BLOB_BYTES))
            .build()?;
        broker.entities().create(&entity).send().await?;
    }
    let over = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&blob_type)
        .limit(ENTITIES)
        .send()
        .await;
    expect_that!(
        &over,
        problem(StatusCode::FORBIDDEN, ErrorType::TooManyResults).with_detail_containing(&format!("with {FITTING} of its {ENTITIES} members written"))
    );
    expect_that!(
        &over,
        problem(StatusCode::FORBIDDEN, ErrorType::TooManyResults).with_detail_containing(&format!("more than the {ceiling} bytes one page may hold"))
    );
    let under = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&blob_type)
        .limit(FITTING)
        .send()
        .await?;
    expect_that!(under.status(), eq(StatusCode::OK));
    expect_that!(under.items(), len(eq(usize::try_from(FITTING)?)));
    Ok(())
}
