//! A type definition is admitted only with a set container and protection.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker::{self, BrokerClient},
    core_context::core_entry,
    entity_matcher::has_attribute,
    hosted_context::HostedContext,
    namespace::Namespace,
    outcome::Done,
    problem::problem,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, headers::Accept},
    model::{Context, ContextEntry, Entity, ErrorType, InlineContext, LocalContext, NgsiLdMediaType, OneOrMany},
};

/// A client that names, in the body of each request, the @context `{"@type": <type_definition>, <the type term>}`
/// beside the core one, where the type term maps `Device_<namespace>` to its own default-context IRI so the type reads
/// back under the core @context.
fn in_body(broker: &BrokerClient, namespace: &Namespace, type_definition: &str) -> Result<BrokerClient> {
    let device = namespace.suffixed("Device");
    let inline = format!(r#"{{"@type": {type_definition}, "{device}": "https://uri.etsi.org/ngsi-ld/default-context/{device}"}}"#).parse::<InlineContext>()?;
    Ok(broker
        .with_context(Context::Multiple(vec![ContextEntry::Inline(inline), core_entry()?]))?
        .with_context_delivery(ContextDelivery::LdJsonBody))
}

/// Pins: Create Entity under a body @context `[{"@type": {"@protected": true}, <the test's own type term>}, core]` and under
/// one whose `@type` definition is `{"@container": "@set", "@protected": true}` answers 201 and Retrieve Entity answers
/// the first Entity with its type and its Attribute, Create Entity under one whose `@type` definition is
/// `{"@id": <an IRI>}` answers 400 `BadRequestData`, and Add @context of a document holding
/// `{"@type": {"@protected": true}}` stores it, Serve @context answers that document as written, Create Entity under a
/// Link header naming it answers 201 and Retrieve Entity under the same Link header answers the Entity with its type and
/// its Attribute
/// Clause: 5.5.7, 5.13.2.4, 5.13.4.4, JSON-LD 1.1 API section 4.2.2
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9087_a_type_definition_is_admitted_only_with_a_set_container_and_protection() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let device_type = namespace.entity_type("Device")?;
    let ids = [
        namespace.urn("Device", "protected")?,
        namespace.urn("Device", "set")?,
        namespace.urn("Device", "identified")?,
        namespace.urn("Device", "stored")?,
    ];
    let [protected_id, set_id, identified_id, stored_id] = &ids;
    let device = |id: &_| {
        Entity::builder()
            .id(Clone::clone(id))
            .entity_type(device_type.clone())
            .property("speed", 1)
            .build()
    };
    let protected = in_body(&broker, &namespace, r#"{"@protected": true}"#)?;
    protected.entities().create(&device(protected_id)?).send().await?.done()?;
    let retrieved = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(protected_id)
        .send()
        .await?;
    expect_that!(&retrieved.outcome.body().id, eq(protected_id));
    expect_that!(retrieved.outcome.body().entity_type, eq(&OneOrMany::one(device_type.clone())));
    expect_that!(retrieved.outcome.body(), has_attribute("speed", property().value(1)));
    let set = in_body(&broker, &namespace, r#"{"@container": "@set", "@protected": true}"#)?;
    set.entities().create(&device(set_id)?).send().await?.done()?;
    let identified = in_body(&broker, &namespace, &format!(r#"{{"@id": "https://example.org/{namespace}/kind"}}"#))?;
    let refused = identified.with_responses().entities().create(&device(identified_id)?).send().await;
    expect_that!(&refused, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    let document = format!(
        r#"{{"@type": {{"@protected": true}}, "{0}": "https://uri.etsi.org/ngsi-ld/default-context/{0}"}}"#,
        namespace.suffixed("Device")
    );
    let stored = HostedContext::add(&broker, &Context::Single(ContextEntry::Inline(document.parse::<InlineContext>()?))).await?;
    let served = broker.with_responses().with_accept(Accept::any()).contexts().serve(&stored.id).send().await?;
    let Context::Single(ContextEntry::Inline(terms)) = LocalContext::parse(str::from_utf8(&served.body)?)?.context else {
        return fail!("the served context is not one inline object");
    };
    expect_that!(
        serde_json::from_str::<serde_json::Value>(&terms.to_string())?,
        eq(&serde_json::from_str::<serde_json::Value>(&document)?)
    );
    let by_link = broker.with_context(Context::Single(stored.entry()?))?;
    by_link.entities().create(&device(stored_id)?).send().await?.done()?;
    let read_by_link = by_link
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(stored_id)
        .send()
        .await?;
    expect_that!(read_by_link.outcome.body().entity_type, eq(&OneOrMany::one(device_type)));
    expect_that!(read_by_link.outcome.body(), has_attribute("speed", property().value(1)));
    Ok(())
}
