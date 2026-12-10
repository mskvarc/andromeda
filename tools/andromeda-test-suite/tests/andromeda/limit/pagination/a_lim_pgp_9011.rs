//! A page refused for its size mints no Entity Map.

use andromeda_test_suite::{answered_status::AnsweredStatus, broker, namespace::Namespace, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        headers::{Accept, NgsiLdEntityMap},
        operation::EntityMapRequest,
    },
    model::{Entity, ErrorType, NgsiLdMediaType},
};

/// Entities the collection holds, more than one page under the ceiling can carry.
const ENTITIES: u32 = 20;

/// Entities a page under the ceiling carries: eight Entities of about 935 kB render to about 7.5 MB.
const FITTING: u32 = 8;

/// Bytes of text in the one Property of each Entity, under the 1,000,000 an entity may hold.
const BLOB_BYTES: usize = 935_000;

/// Pins: Query Entities with `entityMap=true` over twenty Entities of 935,000 bytes each with limit 20 answers 403
/// `TooManyResults` and no `NGSILD-EntityMap` header, and with limit 8 answers 201 with an `NGSILD-EntityMap` header
/// naming a map that holds every Entity the query matches
/// Clause: 5.5.6, 5.5.14, 6.3.10, 6.4.3.2
/// Recorded: clause 5.5.6 leaves the `TooManyResults` threshold to the broker; Andromeda records the Entity Map a
/// query mints only once its page fits `request_limits.max_page_body`, so a refused page leaves no map behind
#[gtest]
#[tokio::test]
async fn a_lim_pgp_9011_a_refused_page_mints_no_entity_map() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let blob_type = namespace.entity_type("Blob")?;
    let mut ids = Vec::new();
    for index in 0..ENTITIES {
        let id = namespace.urn("Blob", format!("{index:04}"))?;
        let entity = Entity::builder()
            .id(id.clone())
            .entity_type(blob_type.clone())
            .property("blob", "x".repeat(BLOB_BYTES))
            .build()?;
        broker.entities().create(&entity).send().await?;
        ids.push(id);
    }
    let entity_map = EntityMapRequest::returned();
    let over = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&blob_type)
        .entity_map(&entity_map)
        .limit(ENTITIES)
        .send()
        .await;
    expect_that!(&over, problem(StatusCode::FORBIDDEN, ErrorType::TooManyResults));
    expect_that!(over.answered_headers().and_then(|headers| headers.get("NGSILD-EntityMap")), none());
    let under = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&blob_type)
        .entity_map(&entity_map)
        .limit(FITTING)
        .send()
        .await?;
    expect_that!(under.status, eq(StatusCode::CREATED));
    expect_that!(under.outcome.items(), len(eq(usize::try_from(FITTING)?)));
    let map_id = under.outcome.entity_map().valid().and_then(NgsiLdEntityMap::id).or_fail()?;
    let map = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entity_maps()
        .retrieve(&map_id)
        .send()
        .await?;
    // Clause 5.5.14: the map fixes every Entity the query matched, not only those of the page.
    expect_that!(&map.entity_map, len(eq(ids.len())));
    for id in &ids {
        expect_that!(map.entity_map.get(id), some(anything()));
    }
    Ok(())
}
