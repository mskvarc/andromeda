//! A scope level spelled NULL is a level like any other.

use andromeda_test_suite::{
    broker,
    identity_matcher::has_id,
    namespace::Namespace,
    nth::nth,
    outcome::Done,
    spelling_matcher::{listing, listing_count},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Scope},
    query::scope_query::ScopeQuery,
};

/// Pins: Query Entities with `scopeQ` `/NULL`, and with `/NULL/Gardens`, selects exactly the Entity holding the
/// Scopes `/NULL/Gardens` and `/NULL`, and its retrieval reads both Scopes back as written
/// Clause: 4.18, 4.19, 5.7.2
/// Recorded: clause 4.18 makes a `ScopeLevel` a unicode letter followed by letters, numbers or `_`, so `NULL` is a
/// level, distinct from the NGSI-LD Null `urn:ngsi-ld:null`
#[gtest]
#[tokio::test]
async fn n_qry_scp_0009_a_scope_level_spelled_null_is_a_level_like_any_other() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let building_type = namespace.entity_type("Building")?;
    let null_id = namespace.urn("Building", "null")?;
    let entities = [
        Entity::builder()
            .id(null_id.clone())
            .entity_type(building_type.clone())
            .scope(["/NULL/Gardens", "/NULL"])
            .build()?,
        Entity::builder()
            .id(namespace.urn("Building", "other")?)
            .entity_type(building_type.clone())
            .scope("/Other")
            .build()?,
    ];
    broker.entities().batch_create(&entities).send().await?.done()?;
    for scope_q in ["/NULL", "/NULL/Gardens"] {
        let page = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .entity_type(&building_type)
            .scope_q(scope_q.parse::<ScopeQuery>()?)
            .send()
            .await?;
        expect_that!(page.items(), len(eq(1)), "scopeQ {scope_q}");
        expect_that!(page.items(), nth(0, has_id(&null_id)), "scopeQ {scope_q}");
    }
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&null_id)
        .send()
        .await?;
    let scope = retrieved.body().scope.as_ref();
    expect_that!(scope, some(listing_count(2)));
    expect_that!(scope, some(listing(&"/NULL/Gardens".parse::<Scope>()?)));
    expect_that!(scope, some(listing(&"/NULL".parse::<Scope>()?)));
    Ok(())
}
