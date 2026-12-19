//! A forwarded q names a term the forwarding context lacks as its absolute IRI, quoted where it holds a dot, and under
//! the client's own context travels with each name as the client's terms spell it, unquoted where it reads back so.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    problem::answered,
    remote_context::RemoteContexts,
    source_answer,
    source_request::SourceRequest,
    written_parameters::send_written,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{
        QueryParameter,
        UncheckedDocument,
        headers::Accept,
        operation::{QueryEntities, RegisterContextSource},
    },
    model::{Context, Lossless, NgsiLdMediaType, RawJson},
    query::{builders::SelectorTypeBuilder, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: Query Entities with q=brand=="x" forwarded to a registration whose `jsonldContext` holds no term for brand
/// reaches the Context Source with the name as the quoted absolute IRI, "<brand IRI>"=="x", the IRI holding a dot, and
/// Query Entities with q="ex:brand"=="x" and with q=ex:brand=="x" forwarded to a registration with no
/// `jsonldContext`, under the @context a Link header names, each reach it as ex:brand=="x"
/// Clause: 4.3.6.6, 4.9, 5.5.7
/// Recorded: clause 4.3.6.6 compacts the forwarded query parameters as JSON-LD section 4.1.5 compacts IRIs, so a name
/// with no term travels as its absolute IRI, which Andromeda writes as a `quotedStr` when it holds a dot; a forwarded
/// q is written by the rule a Subscription's q is read back by, so a name the client quoted travels unquoted where it
/// reads back so
#[gtest]
#[tokio::test]
async fn n_fed_qry_6611_a_forwarded_q_quotes_a_dotted_iri_the_forwarding_context_has_no_term_for() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let contexts = RemoteContexts::start().await?;
    let vocabulary = format!("https://test.andromeda/{namespace}/vocab");
    let veh_type = namespace.entity_type("Veh")?;
    let bus_type = namespace.entity_type("Bus")?;
    contexts
        .serve(
            "jc/client.jsonld",
            &format!(
                r#"{{"@context": {{"brand": "{vocabulary}/brand", "ex": "{vocabulary}/", "Veh_{namespace}": "{vocabulary}/Vehicle", "Bus_{namespace}": "{vocabulary}/Bus"}}}}"#
            ),
            Some("application/ld+json"),
        )
        .await?;
    contexts
        .serve(
            "jc/configured.jsonld",
            &format!(r#"{{"@context": {{"Car_{namespace}": "{vocabulary}/Vehicle"}}}}"#),
            Some("application/ld+json"),
        )
        .await?;
    let linked = broker.with_context(Context::Single(contexts.reference("jc/client.jsonld")?))?;
    source.answer(Method::GET, "/a/ngsi-ld/v1/entities", source_answer::entities(&[])).await?;
    source.answer(Method::GET, "/b/ngsi-ld/v1/entities", source_answer::entities(&[])).await?;
    let configured_id = namespace.registration_id(1)?;
    let configured = CSourceRegistration::builder(source.endpoint("a")?)
        .id(configured_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(veh_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    // The model refuses it (a registration contextSourceInfo), so `contextSourceInfo` is written as text.
    let endpoint = contexts.url("jc/configured.jsonld")?;
    let context_source_info: RawJson = format!(r#"[{{"key": "jsonldContext", "value": "{endpoint}"}}]"#).parse()?;
    let document = UncheckedDocument::try_from(configured.render())?.set_member("contextSourceInfo", &context_source_info);
    let request = linked
        .unchecked(&RegisterContextSource::builder().registration(&configured).build())?
        .document(&document);
    expect_that!(&linked.send_unchecked(request).await, answered(StatusCode::CREATED));
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _configured_cleanup = Cleanup::of(&linked).registration(&configured_id);
    let plain_id = namespace.registration_id(2)?;
    let plain = CSourceRegistration::builder(source.endpoint("b")?)
        .id(plain_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(bus_type.clone()).with_id_pattern(namespace.id_pattern("Bus")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    linked.registrations().register(&plain).send().await?;
    let _plain_cleanup = Cleanup::of(&linked).registration(&plain_id);
    linked
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&veh_type)
        .q(q::attr("brand").eq("x"))
        .send()
        .await?;
    let quoted_iri = format!(r#""{vocabulary}/brand"=="x""#);
    let forwarded = source
        .received_matching(&SourceRequest::new(Method::GET, "/a/ngsi-ld/v1/entities").query("q", quoted_iri.as_str()))
        .await?;
    expect_that!(forwarded, len(eq(1)));
    // The q model writes a name only as an unquoted AttrName, so the q naming a prefixed name is set as written.
    let buses = SelectorTypeBuilder::from(&bus_type).build()?;
    let query = QueryEntities::builder().entity_type(&buses).format(Lossless::Normalized).build();
    let travelling = SourceRequest::new(Method::GET, "/b/ngsi-ld/v1/entities").query("q", r#"ex:brand=="x""#);
    for (sent, q) in [(1, r#""ex:brand"=="x""#), (2, r#"ex:brand=="x""#)] {
        send_written(&linked, &query, &[(QueryParameter::Q, q)]).await?;
        expect_that!(source.received_matching(&travelling).await?, len(eq(sent)), "{q}");
    }
    Ok(())
}
