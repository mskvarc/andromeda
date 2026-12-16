//! An entity map lifetime ending after year 9999 ends on its last instant.

use andromeda_test_suite::{body_json::json_equals, broker, namespace::Namespace, outcome::Done, received_status::ExpectedStatus, wire::request_to};
use chrono::{TimeDelta, Utc};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode, header::ACCEPT};
use ngsi_ld::{
    http::{
        ResponseHead,
        headers::{Accept, NgsiLdEntityMap},
        operation::EntityMapRequest,
    },
    model::{Entity, NgsiLdMediaType},
};

/// Pins: Query Entities with `entityMap` true creates its map, and Retrieve `EntityMap` answers an `expiresAt` of
/// 9999-12-31T23:59:59.999999Z for an `entityMapLifetime` of P10000Y and of P300000Y alike, and one an hour after the
/// query for PT1H
/// Clause: 4.6.3, Table 6.4.3.2-1, 5.2.39, 6.3.19
/// Recorded: Andromeda reading, not v1.9.1: clause 4.6.3 writes a `DateTime`'s year in four digits, and Table
/// 6.4.3.2-1 lets the broker override the requested lifetime, so a lifetime ending after the last instant a
/// `DateTime` spells ends on that instant
#[gtest]
#[tokio::test]
async fn n_map_qen_9023_an_entity_map_lifetime_ending_after_year_9999_ends_on_its_last_instant() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle = Entity::builder()
        .id(namespace.urn("Vehicle", 1)?)
        .entity_type(vehicle_type.clone())
        .property("speed", 50)
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for lifetime in ["P10000Y", "P300000Y"] {
        // The model holds no duration of 300000 years, so the query is sent as written.
        let query = request_to(
            &json,
            Method::GET,
            &format!("entities?type=Vehicle_{namespace}&entityMap=true&entityMapLifetime={lifetime}"),
        )?
        .append_header(ACCEPT, HeaderValue::from_static("application/json"));
        let answer = json.send_unchecked(query).await?;
        expect_that!(answer.status(), eq(StatusCode::CREATED), "{lifetime}");
        let map_id = ResponseHead::new(answer.headers().clone())
            .typed::<NgsiLdEntityMap>()
            .into_valid()
            .or_fail()?
            .id()
            .or_fail()?;
        // The model holds no instant after 9999-12-30T22:00:00Z, so the map is read as received.
        let read = request_to(&json, Method::GET, &format!("entityMaps/{map_id}"))?.append_header(ACCEPT, HeaderValue::from_static("application/json"));
        let map = json.send_unchecked(read).await?;
        expect_that!(map.status(), eq(StatusCode::OK), "{lifetime}");
        expect_that!(map.body(), json_equals("$.expiresAt", "9999-12-31T23:59:59.999999Z"), "{lifetime}");
        broker.entity_maps().delete(&map_id).send().await?;
    }
    let sent = Utc::now();
    let page = json
        .with_heads()
        .entities()
        .query()
        .entity_type(&vehicle_type)
        .entity_map(&EntityMapRequest::returned_for("PT1H".parse()?))
        .send()
        .await?
        .expecting(StatusCode::CREATED)?;
    let answered = Utc::now();
    let map_id = page.entity_map().valid().or_fail()?.id().or_fail()?;
    let map = json.entity_maps().retrieve(&map_id).send().await?;
    let expires_at = chrono::DateTime::<Utc>::from(map.expires_at);
    expect_that!(expires_at, ge(sent + TimeDelta::hours(1) - TimeDelta::seconds(1)));
    expect_that!(expires_at, le(answered + TimeDelta::hours(1) + TimeDelta::seconds(1)));
    broker.entity_maps().delete(&map_id).send().await?;
    Ok(())
}
