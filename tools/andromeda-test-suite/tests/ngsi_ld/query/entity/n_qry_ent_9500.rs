//! A query member written under a term redefining its core term is read as its expansion.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    outcome::Done,
    problem::{answered, problem},
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::model::{Entity, ErrorType};

/// Pins: Query Entities by `POST /entityOperations/query` as application/ld+json under a body @context defining
/// `ents` for `entities` typed `@id`, with `ents` selecting the type of one created Entity, answers 200 with that
/// Entity; under a body @context defining `coords` for the `GeoJSON` `coordinates` with no `@list` container, a query
/// whose `geoQ` writes `coords` answers 400 `BadRequestData` naming `coordinates`
/// Clause: 5.5.7, 5.7.2, Table 5.2.23-1, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm)
///
/// A type mapping changes nothing for an object, so the selectors under `ents` mean what they mean under `entities`.
/// The term for `coordinates` drops its `@list` container, so the positions expand to a set, which no geometry holds.
#[gtest]
#[tokio::test]
async fn n_qry_ent_9500_a_member_under_a_term_redefining_its_core_term_is_read_as_its_expansion() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 50)
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;

    // The query model writes `entities` under its core term only, so the body is written as text.
    let selecting = format!(
        r#"{{"@context": {{"ents": {{"@id": "https://uri.etsi.org/ngsi-ld/entities", "@type": "@id"}}}}, "type": "Query", "ents": [{{"type": "{vehicle_type}"}}]}}"#
    );
    let request = ld_json_request_to(&broker, Method::POST, "entityOperations/query", &selecting)?;
    expect_that!(
        &broker.send_unchecked(request).await,
        answered(StatusCode::OK).with_body_containing(vehicle_id.as_str())
    );

    // The geometry model writes `coordinates` under its core term only, so the body is written as text.
    let located = format!(
        r#"{{"@context": {{"coords": "https://purl.org/geojson/vocab#coordinates"}}, "type": "Query", "entities": [{{"type": "{vehicle_type}"}}], "geoQ": {{"geometry": "Point", "coords": [1.5, 2.5], "georel": "near;maxDistance==10"}}}}"#
    );
    let request = ld_json_request_to(&broker, Method::POST, "entityOperations/query", &located)?;
    expect_that!(
        &broker.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("'coordinates'")
    );
    broker.entities().delete(&vehicle_id).send().await?;
    Ok(())
}
