//! A tenant a creating request provisioned is answered as nonexistent until a creating operation commits in it.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    entity_matcher::has_attribute,
    paced_resend::resent_while_paced,
    problem::{answered, problem},
    remote_context::{RemoteContexts, ServedAnswer},
    unprovisioned_tenant::UnprovisionedTenant,
};
use googletest::prelude::*;
use http::{HeaderName, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{Context, Entity, ErrorType, NgsiLdMediaType},
};

/// Pins: on the durable broker, a Create Entity naming a Tenant it does not know, under a Link naming an @context its
/// origin serves once and answers 404 afterwards, answers 504 `LdContextNotAvailable` and leaves the broker's server
/// holding one database bearing the Tenant's name, the one its registry row names; Query Entities on the Tenant then
/// answers 404 `NonexistentTenant` echoing the Tenant, and once a Create Entity of a Vehicle with speed 55 there
/// answers 201, Retrieve Entity answers the Vehicle with speed 55
/// Clause: 5.5.10, 5.5.6, 5.6.1, 5.7.1, 6.3.14
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda judges a creating
/// request naming a Tenant it does not know before it builds the Tenant's database, and the Tenant's own services
/// judge it again once it is built, downloading its @context afresh; a request the second judgement refuses leaves
/// the Tenant registered with a database, and the Tenant is answered as nonexistent until a creating operation has
/// committed information in it
#[gtest]
#[tokio::test]
async fn a_ten_prv_9033_a_provisioned_tenant_is_nonexistent_until_a_creating_operation_commits_in_it() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let namespace = &new.namespace;
    let contexts = RemoteContexts::start().await?;
    let vanishing = "ctx/vanishing.jsonld";
    let document = format!(r#"{{"@context": {{"speed": "https://test.andromeda/{namespace}/speed"}}}}"#);
    contexts
        .serve_then(
            vanishing,
            (&document, ServedAnswer::ok().with_media_type("application/ld+json")),
            (&document, ServedAnswer::ok().with_status(StatusCode::NOT_FOUND)),
        )
        .await?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 55)
        .build()?;
    let linked = new.client.with_context(Context::Single(contexts.reference(vanishing)?))?;
    let refused = resent_while_paced(async || linked.with_responses().entities().create(&vehicle).send().await).await;
    expect_that!(&refused, problem(StatusCode::GATEWAY_TIMEOUT, ErrorType::LdContextNotAvailable));
    new.expect_provisioned().await?;
    let queried = new
        .client
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&vehicle_type)
        .send()
        .await;
    expect_that!(
        &queried,
        problem(StatusCode::NOT_FOUND, ErrorType::NonexistentTenant).with_header(HeaderName::from_static("ngsild-tenant"), AsRef::<str>::as_ref(&new.tenant))
    );
    let created = resent_while_paced(async || new.client.with_responses().entities().create(&vehicle).send().await).await;
    expect_that!(&created, answered(StatusCode::CREATED));
    let retrieved = new
        .client
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&vehicle_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("speed", any_attribute().value(55)));
    Ok(())
}
