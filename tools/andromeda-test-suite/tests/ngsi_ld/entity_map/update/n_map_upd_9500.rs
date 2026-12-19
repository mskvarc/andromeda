//! An `EntityMap` expiry written under a term redefining `expiresAt` is read as its expansion.

use andromeda_test_suite::{
    broker,
    core_context::under_inline_context,
    namespace::Namespace,
    outcome::Done,
    problem::answered,
    received_status::ExpectedStatus,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::UpdateEntityMap},
    model::{DateTime, Entity, NgsiLdMediaType, RawJson},
    registration::EntityMapFragment,
};

/// Pins: Update `EntityMap` as application/ld+json under a body @context defining `exp` for `expiresAt` with an `@set`
/// container and no type mapping, with `exp` written as `["2099-01-01T00:00:00Z"]`, answers 204, and Retrieve
/// `EntityMap` answers `expiresAt` 2099-01-01T00:00:00Z
/// Clause: 5.5.4, 5.5.7, 5.14.2.3, Table 5.2.39-1, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm)
///
/// The term for `expiresAt` drops its `DateTime` type mapping, so expansion reads the set of one as one plain string,
/// which in the place of `expiresAt` is the date-time.
#[gtest]
#[tokio::test]
async fn n_map_upd_9500_an_expiry_under_a_term_redefining_expires_at_is_read_as_its_expansion() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let entities = [Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 50)
        .build()?];
    broker.entities().batch_create(&entities).send().await?.done()?;
    let created = broker
        .with_heads()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entity_maps()
        .create()
        .entity_type(&vehicle_type)
        .send()
        .await?
        .expecting(StatusCode::CREATED)?;
    let map_id = &created.body().id;
    let expiry = "2099-01-01T00:00:00Z".parse::<DateTime>()?;
    let moved = EntityMapFragment::new(expiry);
    let update = UpdateEntityMap::builder().id(map_id).fragment(&moved).build();
    let set_term = under_inline_context(&broker, r#"{"exp": {"@id": "https://uri.etsi.org/ngsi-ld/expiresAt", "@container": "@set"}}"#)?;
    // The update model writes `expiresAt` under its core term only, so the member under the term is written as text.
    let expiries: RawJson = r#"["2099-01-01T00:00:00Z"]"#.parse()?;
    let document = UncheckedDocument::empty().set_member("exp", &expiries);
    let request = set_term.unchecked(&update)?.document(&document);
    expect_that!(&set_term.send_unchecked(request).await, answered(StatusCode::NO_CONTENT));
    let map = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entity_maps()
        .retrieve(map_id)
        .send()
        .await?;
    expect_that!(&map.expires_at, eq(&expiry));
    broker.entity_maps().delete(map_id).send().await?;
    broker.entities().delete(&vehicle_id).send().await?;
    Ok(())
}
