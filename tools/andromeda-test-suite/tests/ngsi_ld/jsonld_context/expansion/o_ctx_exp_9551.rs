//! A value under a language map term or a JSON term of the request's @context keeps `@none` and reads back as written.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    hosted_context::HostedContext,
    namespace::Namespace,
    outcome::Done,
    value::object,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{ContextDelivery, headers::Accept},
    model::{Context, ContextEntry, Entity, InlineContext, NgsiLdMediaType, Value},
};

/// Pins: Create Entity under a body @context defining lm as a term with an `@language` container and settings as a
/// term typed `@json` answers 201 for the Property p whose value is `{"lm": {"@none": "x", "en": "y"}}` and the
/// Property q whose value is `{"settings": {"@none": 1, "k": [1, 2]}}`, and Retrieve Entity under a stored copy of the
/// @context answers both values as written
/// Clause: 4.6.4, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm steps 13.6 and 13.7)
/// Recorded: Andromeda refuses a key JSON-LD 1.1 expansion drops from a value; `@none` keys a language map (section
/// 9.16) and the value of a term typed `@json` is one JSON literal (step 13.6), so expansion keeps both and they are
/// admitted
#[gtest]
#[tokio::test]
async fn o_ctx_exp_9551_a_value_under_a_language_map_or_json_term_keeps_none_and_reads_back_as_written() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let token = namespace.token();
    let document = format!(
        r#"{{"lm": {{"@id": "https://example.org/{token}/lm", "@container": "@language"}}, "settings": {{"@id": "https://example.org/{token}/settings", "@type": "@json"}}}}"#
    );
    let writer = broker
        .with_context(Context::Single(ContextEntry::Inline(document.parse::<InlineContext>()?)))?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let stored = HostedContext::add(&broker, &Context::Single(ContextEntry::Inline(document.parse::<InlineContext>()?))).await?;
    let reader = broker
        .with_context(Context::Single(stored.entry()?))?
        .with_accept(Accept::new(NgsiLdMediaType::Json));
    let shop_id = namespace.urn("Shop", "kept-under-terms")?;
    let languages = object([("lm", object([("@none", Value::from("x")), ("en", Value::from("y"))]))]);
    let settings = object([(
        "settings",
        object([("@none", Value::from(1)), ("k", Value::Array(vec![Value::from(1), Value::from(2)]))]),
    )]);
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("p", languages.clone())
        .property("q", settings.clone())
        .build()?;
    writer.entities().create(&shop).send().await?.done()?;
    let retrieved = reader.entities().retrieve(&shop_id).send().await?;
    expect_that!(retrieved.body(), has_attribute("p", property().value(languages)));
    expect_that!(retrieved.body(), has_attribute("q", property().value(settings)));
    Ok(())
}
