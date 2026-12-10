//! A `GeoJSON` page over the page byte ceiling is refused, and one under it is served.

use andromeda_test_suite::{broker, budget::Budget, config::SuiteConfig, namespace::Namespace, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        ErrorType,
        NgsiLdMediaType,
        geometry::{Position, Shape},
    },
};

/// Entities the collection holds; their rendered size is what the ceiling is held against.
const ENTITIES: u32 = 9;

/// Bytes of text in the one Property of each Entity, under the 1,000,000 an entity may hold.
const BLOB_BYTES: usize = 935_000;

/// Pins: Query Entities as `application/geo+json` over nine located Entities of 935,000 bytes each answers 200 with
/// a `FeatureCollection` of 8 Features with limit 8, about 7.5 MB under the ceiling of 8 MiB, and answers 403
/// `TooManyResults` naming the ceiling with limit 9
/// Clause: 4.5.16.3, 5.5.6, 5.5.9.1
/// Recorded: clause 5.5.6 leaves the `TooManyResults` threshold to the broker; Andromeda holds the `FeatureCollection`
/// envelope and every Feature of a page to `request_limits.max_page_body` (8 MiB on this stack) as it writes them
#[gtest]
#[tokio::test]
async fn a_lim_pgp_9012_a_geojson_page_over_the_byte_ceiling_is_refused_and_one_under_it_is_served() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ceiling = SuiteConfig::get()?.budget(Budget::PageBytes)?;
    let blob_type = namespace.entity_type("Blob")?;
    for index in 0..ENTITIES {
        let entity = Entity::builder()
            .id(namespace.urn("Blob", format!("{index:04}"))?)
            .entity_type(blob_type.clone())
            .property("blob", "x".repeat(BLOB_BYTES))
            .geo_property("location", Shape::Point(Position::try_new(2.3522, 48.8566)?))
            .build()?;
        broker.entities().create(&entity).send().await?;
    }
    let under = broker
        .with_accept(Accept::new(NgsiLdMediaType::GeoJson))
        .entities()
        .query_geo_json()
        .entity_type(&blob_type)
        .limit(ENTITIES - 1)
        .send()
        .await?;
    expect_that!(under.status(), eq(StatusCode::OK));
    expect_that!(under.items(), len(eq(usize::try_from(ENTITIES - 1)?)));
    let over = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::GeoJson))
        .entities()
        .query_geo_json()
        .entity_type(&blob_type)
        .limit(ENTITIES)
        .send()
        .await;
    expect_that!(
        &over,
        problem(StatusCode::FORBIDDEN, ErrorType::TooManyResults).with_detail_containing(&format!("more than the {ceiling} bytes one page may hold"))
    );
    Ok(())
}
