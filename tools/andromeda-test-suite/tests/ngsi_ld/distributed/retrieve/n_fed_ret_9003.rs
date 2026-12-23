//! A forwarded retrieval leaves the client's `lang` to the broker that answers it.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    entity_matcher::has_attribute,
    forwarded_query::query_values,
    namespace::Namespace,
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, LanguageMap, LanguageProperty, NgsiLdMediaType},
    query::language_filter::LanguageFilter,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over an inclusive source advertising `retrieveEntity` for the type, Retrieve Entity with `lang` ranking
/// `de` above `en` reaches the source without a `lang`, and the source's `LanguageProperty` is answered as the
/// Property of its German entry
/// Clause: 5.7.1.4, 5.7.1.5, 4.15
/// Recorded: clause 5.7.1.5 converts the Attributes that are returned, which the broker answering the client writes from
/// the merged Entity, so a source is asked for the whole `LanguageProperty`
#[gtest]
#[tokio::test]
async fn n_fed_ret_9003_a_forwarded_retrieval_leaves_the_client_lang_here() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", "lang")?;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.endpoint("r")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);
    let held = Entity::output_builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type)
        .language_property(
            "name",
            LanguageProperty::builder(LanguageMap::try_from_pairs([("en", "Tower"), ("de", "Turm")])?),
        )
        .build()?;
    let path = format!("/r/ngsi-ld/v1/entities/{vehicle_id}");
    source.answer(Method::GET, &path, source_answer::entity(&held)).await?;
    let lang: LanguageFilter = "de,en;q=0.5".parse()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&vehicle_id)
        .lang(lang)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("name", property().value("Turm").lang("de")));
    let asked = source.received_on(Method::GET, &path).await?;
    expect_that!(asked, len(eq(1)));
    expect_that!(asked.first().map(|request| query_values(request, "lang")), some(is_empty()));
    Ok(())
}
