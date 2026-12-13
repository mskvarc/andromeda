//! A provisional tenant whose database an unfinished drop left invalid is retired, and its next write creates it afresh.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    entity_matcher::has_attribute,
    eventually::{Poll, delivery_deadline, eventually},
    namespace::Namespace,
    paced_resend::resent_while_paced,
    problem::{answered, problem},
    remote_context::{RemoteContexts, ServedAnswer},
    tenant_catalogue::TenantCatalogue,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Context, Entity, ErrorType, NgsiLdMediaType},
};
use std::time::Duration;

/// The `tenancy.provisional_tenant_lifetime` of the retiring broker.
const PROVISIONAL_LIFETIME: Duration = Duration::from_secs(31);

/// Pins: on a broker retiring a provisional Tenant untouched for 31 s, a Create Entity on a new Tenant under a Link
/// naming an @context its origin serves once and answers 404 afterwards, refused with 504 `LdContextNotAvailable`,
/// leaves the Tenant registered with a database; once the server marks that database invalid, as a `DROP DATABASE` a
/// server restart cut short leaves it, the broker drops the database and removes the Tenant's registry row within
/// those 31 s and one delivery deadline, and a Create Entity of a Vehicle with speed 55 on the Tenant then answers
/// 201 and Retrieve Entity answers it with speed 55
/// Clause: 5.5.10, 5.5.6, 5.6.1, 5.7.1
/// Tenant: private (the subject is retiring a tenant's database)
/// Recorded: Andromeda deployment, not v1.9.1: clause 5.5.10 makes implicit Tenant creation an implementation option;
/// Andromeda judges a creating operation naming a new Tenant before it prepares the Tenant's database, and the
/// Tenant's own services judge it again once the database is prepared, downloading its @context afresh, so a request
/// the second judgement refuses leaves the Tenant provisional with a database; Andromeda drops that database with the
/// Tenant's registry row once it has held no information for `tenancy.provisional_tenant_lifetime`, an invalid
/// database included, since no request can read one
#[gtest]
#[tokio::test]
async fn a_ten_ret_9001_a_provisional_tenant_whose_database_an_unfinished_drop_left_invalid_is_retired_and_created_afresh() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Retiring)?;
    let tenant_name = namespace.tenant()?;
    let tenant = broker.with_tenant(tenant_name.clone());
    let catalogue = TenantCatalogue::of(BrokerRole::Retiring)?;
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
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .property("speed", 55)
        .build()?;
    let linked = tenant.with_context(Context::Single(contexts.reference(vanishing)?))?;
    let refused = resent_while_paced(async || linked.with_responses().entities().create(&vehicle).send().await).await;
    expect_that!(&refused, problem(StatusCode::GATEWAY_TIMEOUT, ErrorType::LdContextNotAvailable));
    let database = catalogue.registered_database(&tenant_name).await?.or_fail()?;
    expect_that!(catalogue.holds(&database).await?, eq(true));
    catalogue.mark_invalid(&database).await?;
    eventually(PROVISIONAL_LIFETIME + delivery_deadline(), || async {
        match catalogue.registered_database(&tenant_name).await {
            Ok(None) => Poll::Ready(Ok(())),
            Ok(Some(held)) => Poll::Pending(format!("the registry still holds the tenant with database {held}")),
            Err(error) => Poll::Ready(Err(error)),
        }
    })
    .await??;
    expect_that!(catalogue.holds(&database).await?, eq(false));
    let created = resent_while_paced(async || tenant.with_responses().entities().create(&vehicle).send().await).await;
    expect_that!(&created, answered(StatusCode::CREATED));
    let retrieved = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&vehicle_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("speed", any_attribute().value(55)));
    Ok(())
}
