//! A forwarded body context leaves out the base of the client's context.

use andromeda_test_suite::{
    base_identifiers::{BaseIdentifiers, base_definition},
    body_json::{json_absent, json_equals},
    broker,
    config::SuiteConfig,
    context_source::ContextSource,
    core_context::core_entry,
    namespace::Namespace,
    problem::answered,
    remote_context::RemoteContexts,
    source_answer,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::{
    http::{ContextDelivery, operation::CreateEntity},
    model::{Context, ContextEntry, Entity},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};
use serde_json::json;
use std::str;

/// Pins: Create Entity as application/ld+json under the body @context `[{"@base": <base>}, <user context>, core]`,
/// forwarded to an application/ld+json source, carries an @context of `{}` where the client's definition held only
/// `@base`, then the user context and the core @context in order, holds no `@base` member anywhere, and names the
/// entity by the absolute URI the client wrote
/// Clause: 4.3.6.6, 5.5.7, 6.3.5
/// Recorded: clause 5.5.7 leaves it to the broker which @context a forwarded body carries; Andromeda keeps the
/// positions of the client's entries and drops what sets a base IRI, since no NGSI-LD document has one
#[gtest]
#[tokio::test]
async fn o_fed_wrt_6606_a_forwarded_body_context_leaves_out_the_base_of_the_clients_context() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let contexts = RemoteContexts::start().await?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let core_context = SuiteConfig::get()?.core_context().as_str().to_owned();
    let client_url = contexts.url("jc/client.jsonld")?;
    contexts
        .serve(
            "jc/client.jsonld",
            &format!(
                r#"{{
      "@context": {{
        "spd": "https://test.andromeda/{namespace}/vocab/speed",
        "Veh_{namespace}": "https://test.andromeda/{namespace}/vocab/Vehicle"
      }}
    }}"#
            ),
            Some("application/ld+json"),
        )
        .await?;
    let linked = broker.with_context(Context::Single(contexts.reference("jc/client.jsonld")?))?;
    let body_context = broker
        .with_context(Context::Multiple(vec![
            ContextEntry::Inline(base_definition(Some(ids.base()))?),
            contexts.reference("jc/client.jsonld")?,
            core_entry()?,
        ]))?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    source
        .answer(
            Method::POST,
            "/ngsi-ld/v1/entities",
            source_answer::text(StatusCode::CREATED, HeaderValue::from_static("application/json"), ""),
        )
        .await?;
    let vehicle_id = ids.under("vehicle")?;
    let veh_type = namespace.entity_type("Veh")?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(veh_type.clone()).with_id(vehicle_id.clone())])
            .property_names(["spd"])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::CreateEntity])
        .context_source_info(("contentType", "application/ld+json"))
        .build()?;
    linked.registrations().register(&registration).send().await?;
    let vehicle = Entity::builder().id(vehicle_id.clone()).entity_type(veh_type).property("spd", 50).build()?;
    let request = body_context.unchecked(&CreateEntity::builder().entity(&vehicle).build())?;
    expect_that!(&body_context.send_unchecked(request).await, answered(StatusCode::CREATED));
    let forwarded = source.received_on(Method::POST, "/ngsi-ld/v1/entities").await?;
    expect_that!(forwarded, len(eq(1)));
    let body = forwarded.first().or_fail()?.body.as_slice();
    expect_that!(body, json_equals("$['@context']", json!([{}, client_url.as_str(), core_context.as_str()])));
    expect_that!(body, json_absent("$..['@base']"));
    expect_that!(str::from_utf8(body)?, not(contains_substring("@base")));
    expect_that!(body, json_equals("$.id", vehicle_id.as_str()));
    Ok(())
}
